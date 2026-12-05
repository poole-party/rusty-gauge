//! The gear the tachometer shows in its center, combined from the two CAN
//! frames that carry it (see [`crate::can`]): the gear number from 0x0FD, and
//! the neutral and reverse flags from 0x165.

pub use crate::can::ShiftStatus;
use crate::can::{GEAR_TIMEOUT_MS, decode_gear_number, decode_shift_status};

/// A gear of the six-speed manual gearbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gear {
    Neutral,
    Reverse,
    /// 1st to 6th.
    Forward(u8),
}

impl Gear {
    /// The character the tach shows for this gear.
    pub fn symbol(self) -> char {
        match self {
            Gear::Neutral => 'N',
            Gear::Reverse => 'R',
            Gear::Forward(n) => char::from_digit(n as u32, 10).unwrap_or('?'),
        }
    }

    /// The gear from 0x0FD's gear number and 0x165's flags, either of which
    /// may be missing: reverse first, then neutral, then the number if it is
    /// a gear (1–6). Anything else is no reading.
    pub fn from_parts(number: Option<u8>, shift: Option<ShiftStatus>) -> Option<Gear> {
        match (number, shift) {
            (_, Some(s)) if s.reverse() => Some(Gear::Reverse),
            (_, Some(s)) if s.neutral() => Some(Gear::Neutral),
            (Some(n @ 1..=6), _) => Some(Gear::Forward(n)),
            _ => None,
        }
    }
}

/// The gear demo mode shows `fraction` (0 to 1) of the way up the sweep: 1st
/// at the bottom, stepping up evenly to 6th at the top.
pub fn demo_gear(fraction: f32) -> Gear {
    let step = libm::floorf(fraction * 6.0) as i32;
    Gear::Forward((1 + step).clamp(1, 6) as u8)
}

/// The latest gear fields read off the bus, each with when it arrived.
#[derive(Clone, Copy, Debug, Default)]
pub struct GearTracker {
    number: Option<(u8, u64)>,
    shift: Option<(ShiftStatus, u64)>,
    /// The last gear 0x0FD named (1–6), kept while its frames keep coming.
    /// The engine computer may not know the gear mid-shift (0 or 7), and the
    /// gear shouldn't flash `−` then.
    held: Option<u8>,
}

impl GearTracker {
    pub const fn new() -> Self {
        Self { number: None, shift: None, held: None }
    }

    /// Takes in a frame that arrived at `now_ms`. Returns whether a field
    /// worth logging changed: the gear number, or 0x165's clutch, reverse or
    /// neutral fields, PR #32's reverse bits included (the ratio changes all
    /// the time, so it doesn't count).
    pub fn receive(&mut self, id: u16, data: &[u8], now_ms: u64) -> bool {
        if let Some(n) = decode_gear_number(id, data) {
            let changed = self.number() != Some(n);
            self.number = Some((n, now_ms));
            if (1..=6).contains(&n) {
                self.held = Some(n);
            }
            changed
        } else if let Some(s) = decode_shift_status(id, data) {
            let logged = |s: ShiftStatus| (s.clutch, s.reverse_bits, s.select, s.reverse_select);
            let changed = self.shift().map(logged) != Some(logged(s));
            self.shift = Some((s, now_ms));
            changed
        } else {
            false
        }
    }

    /// Drops each field that has had no frame for [`GEAR_TIMEOUT_MS`] by
    /// `now_ms`. Returns whether any was dropped.
    pub fn expire(&mut self, now_ms: u64) -> bool {
        let stale = |t: u64| now_ms >= t + GEAR_TIMEOUT_MS;
        let mut dropped = false;
        if self.number.is_some_and(|(_, t)| stale(t)) {
            self.number = None;
            self.held = None;
            dropped = true;
        }
        if self.shift.is_some_and(|(_, t)| stale(t)) {
            self.shift = None;
            dropped = true;
        }
        dropped
    }

    /// When the first live field goes stale, if any is live.
    pub fn stale_at(&self) -> Option<u64> {
        let number = self.number.map(|(_, t)| t + GEAR_TIMEOUT_MS);
        let shift = self.shift.map(|(_, t)| t + GEAR_TIMEOUT_MS);
        number.into_iter().chain(shift).min()
    }

    pub fn clear(&mut self) {
        *self = Self::new();
    }

    /// The gear to show, if there is a reading. An unknown gear number (0 or
    /// 7) shows the last gear 0x0FD named, if it has named one since its
    /// frames last stopped.
    pub fn gear(&self) -> Option<Gear> {
        let number = self.number().map(|n| if (1..=6).contains(&n) { n } else { self.held.unwrap_or(n) });
        Gear::from_parts(number, self.shift())
    }

    /// The raw gear number from 0x0FD (0–7), while live.
    pub fn number(&self) -> Option<u8> {
        self.number.map(|(n, _)| n)
    }

    /// 0x165's fields, while live.
    pub fn shift(&self) -> Option<ShiftStatus> {
        self.shift.map(|(s, _)| s)
    }
}

/// The shortest time between two `CAN gear:` log lines. 0x165 arrives every
/// 10 ms, and a line takes about 17 ms to send over a 115200-baud UART, so a
/// field that changed in every frame would otherwise hold up the CAN task.
pub const GEAR_LOG_INTERVAL_MS: u64 = 100;

/// Spaces out the `CAN gear:` log lines. A change logs at once if the last
/// line is at least [`GEAR_LOG_INTERVAL_MS`] old, and otherwise waits for the
/// first frame after that, so a burst of changes still ends with a line
/// showing the latest state.
#[derive(Clone, Copy, Debug, Default)]
pub struct LogThrottle {
    pending: bool,
    last_ms: Option<u64>,
}

impl LogThrottle {
    pub const fn new() -> Self {
        Self { pending: false, last_ms: None }
    }

    /// Whether to log now, at `now_ms`, given whether a logged field has just
    /// changed.
    pub fn due(&mut self, changed: bool, now_ms: u64) -> bool {
        self.pending |= changed;
        if !self.pending || self.last_ms.is_some_and(|t| now_ms < t + GEAR_LOG_INTERVAL_MS) {
            return false;
        }
        self.pending = false;
        self.last_ms = Some(now_ms);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;

    /// An 8-byte 0x0FD frame whose gear field is `n`.
    fn gear_frame(n: u8) -> [u8; 8] {
        [0x21, 0x05, n << 1, 0x00, 0x1E, 0x00, 0x61, 0x10]
    }

    /// An 8-byte 0x165 frame with bytes 2, 3 and 4 set.
    fn shift_frame(b2: u8, b3: u8, b4: u8) -> [u8; 8] {
        [0, 0, b2, b3, b4, 0, 0, 0]
    }

    const IN_GEAR: ShiftStatus = ShiftStatus { clutch: 23, reverse_bits: 0, select: 1, reverse_select: 0, ratio: 0 };
    const NEUTRAL: ShiftStatus = ShiftStatus { select: 2, ..IN_GEAR };
    const REVERSE: ShiftStatus = ShiftStatus { reverse_bits: 0b11, ..IN_GEAR };

    #[test]
    fn reverse_beats_neutral_beats_the_gear_number() {
        assert_eq!(Gear::from_parts(Some(3), Some(REVERSE)), Some(Gear::Reverse));
        assert_eq!(Gear::from_parts(Some(3), Some(ShiftStatus { select: 2, ..REVERSE })), Some(Gear::Reverse));
        assert_eq!(Gear::from_parts(Some(3), Some(NEUTRAL)), Some(Gear::Neutral));
        assert_eq!(Gear::from_parts(Some(3), Some(IN_GEAR)), Some(Gear::Forward(3)));
    }

    #[test]
    fn unknown_gear_numbers_show_no_reading() {
        assert_eq!(Gear::from_parts(Some(0), Some(IN_GEAR)), None);
        assert_eq!(Gear::from_parts(Some(7), Some(IN_GEAR)), None);
        assert_eq!(Gear::from_parts(None, Some(IN_GEAR)), None);
        assert_eq!(Gear::from_parts(None, None), None);
        // Each frame still counts on its own.
        assert_eq!(Gear::from_parts(None, Some(NEUTRAL)), Some(Gear::Neutral));
        assert_eq!(Gear::from_parts(Some(4), None), Some(Gear::Forward(4)));
        assert_eq!(Gear::from_parts(Some(6), None), Some(Gear::Forward(6)));
    }

    #[test]
    fn cruise_control_on_shows_the_gear() {
        // Byte 3 = 1 is cruise control on, not reverse.
        assert_eq!(Gear::from_parts(Some(5), Some(ShiftStatus { reverse_bits: 0b01, ..IN_GEAR })), Some(Gear::Forward(5)));
    }

    #[test]
    fn symbols() {
        let all: String = (1..=6).map(|n| Gear::Forward(n).symbol()).chain([Gear::Neutral.symbol(), Gear::Reverse.symbol()]).collect();
        assert_eq!(all, "123456NR");
    }

    #[test]
    fn demo_gear_steps_through_all_six() {
        assert_eq!(demo_gear(0.0), Gear::Forward(1));
        assert_eq!(demo_gear(0.17), Gear::Forward(2));
        assert_eq!(demo_gear(0.5), Gear::Forward(4));
        assert_eq!(demo_gear(0.999), Gear::Forward(6));
        assert_eq!(demo_gear(1.0), Gear::Forward(6));
    }

    #[test]
    fn a_new_tracker_has_no_gear() {
        let t = GearTracker::new();
        assert_eq!((t.gear(), t.number(), t.shift(), t.stale_at()), (None, None, None, None));
    }

    #[test]
    fn tracker_combines_both_frames_and_times_out() {
        let mut t = GearTracker::new();
        assert!(t.receive(0x0FD, &gear_frame(3), 0));
        assert_eq!(t.gear(), Some(Gear::Forward(3)));
        assert!(!t.receive(0x0FD, &gear_frame(3), 20));
        assert!(t.receive(0x165, &shift_frame(22, 0, 0x10), 30));
        assert_eq!(t.gear(), Some(Gear::Neutral));
        assert_eq!(t.stale_at(), Some(520));
        assert!(!t.expire(519));
        assert!(t.expire(520));
        assert_eq!((t.number(), t.gear()), (None, Some(Gear::Neutral)));
        assert_eq!(t.stale_at(), Some(530));
        assert!(t.expire(530));
        assert_eq!((t.gear(), t.stale_at()), (None, None));
    }

    #[test]
    fn tracker_reports_changes_in_logged_fields_only() {
        let mut t = GearTracker::new();
        let mut f = shift_frame(23, 0, 0x08);
        assert!(t.receive(0x165, &f, 0));
        f[6] = 0x0B; // ratio only
        assert!(!t.receive(0x165, &f, 10));
        assert_eq!(t.shift().unwrap().ratio, 0x0B00); // but it's kept
        f[2] = 25; // clutch in
        assert!(t.receive(0x165, &f, 20));
        assert!(!t.receive(0x202, &[0x0D, 0xAC, 0, 0, 0, 0, 0, 0], 30));
        assert_eq!(t.number(), None);
    }

    #[test]
    fn tracker_logs_a_change_in_pr_32s_reverse_bits() {
        let mut t = GearTracker::new();
        assert!(t.receive(0x165, &shift_frame(23, 0, 0x08), 0));
        // Only byte 4's bits 7–6 change: PR #32's reverse.
        assert!(t.receive(0x165, &shift_frame(23, 0, 0xC8), 10));
    }

    #[test]
    fn tracker_holds_the_last_gear_through_unknown_numbers() {
        let mut t = GearTracker::new();
        t.receive(0x0FD, &gear_frame(3), 0);
        // Mid-shift the engine computer may not know the gear.
        t.receive(0x0FD, &gear_frame(0), 20);
        assert_eq!(t.gear(), Some(Gear::Forward(3)));
        t.receive(0x0FD, &gear_frame(7), 40);
        assert_eq!(t.gear(), Some(Gear::Forward(3)));
        t.receive(0x0FD, &gear_frame(4), 60);
        assert_eq!(t.gear(), Some(Gear::Forward(4)));
        assert_eq!(t.number(), Some(4)); // the log still gets the raw number
    }

    #[test]
    fn neutral_and_reverse_beat_a_held_gear() {
        let mut t = GearTracker::new();
        t.receive(0x0FD, &gear_frame(3), 0);
        t.receive(0x0FD, &gear_frame(0), 10);
        t.receive(0x165, &shift_frame(23, 0, 0x10), 20);
        assert_eq!(t.gear(), Some(Gear::Neutral));
        t.receive(0x165, &shift_frame(23, 0x03, 0x08), 30);
        assert_eq!(t.gear(), Some(Gear::Reverse));
        t.receive(0x165, &shift_frame(23, 0, 0x08), 40);
        assert_eq!(t.gear(), Some(Gear::Forward(3)));
    }

    #[test]
    fn a_held_gear_goes_when_the_gear_frame_stops() {
        let mut t = GearTracker::new();
        t.receive(0x0FD, &gear_frame(3), 0);
        t.receive(0x0FD, &gear_frame(0), 100);
        assert!(t.expire(600));
        assert_eq!(t.gear(), None);
        // Back, but still unknown: nothing left to hold.
        t.receive(0x0FD, &gear_frame(0), 700);
        assert_eq!(t.gear(), None);
    }

    #[test]
    fn an_unknown_number_with_nothing_to_hold_is_no_reading() {
        let mut t = GearTracker::new();
        t.receive(0x0FD, &gear_frame(0), 0);
        t.receive(0x165, &shift_frame(23, 0, 0x08), 0);
        assert_eq!(t.gear(), None);
    }

    #[test]
    fn log_throttle_logs_a_first_change_at_once_and_nothing_without_changes() {
        let mut l = LogThrottle::new();
        assert!(!l.due(false, 0));
        assert!(l.due(true, 5));
        assert!(!l.due(false, 500));
    }

    #[test]
    fn log_throttle_holds_a_change_until_the_interval_passes() {
        let mut l = LogThrottle::new();
        assert!(l.due(true, 0));
        assert!(!l.due(true, 30));
        assert!(!l.due(false, 99));
        // Still pending: logs the state as it is now, then nothing is left.
        assert!(l.due(false, GEAR_LOG_INTERVAL_MS));
        assert!(!l.due(false, 150));
        assert!(l.due(true, 2 * GEAR_LOG_INTERVAL_MS));
    }

    #[test]
    fn log_throttle_caps_a_field_that_changes_every_frame() {
        let mut l = LogThrottle::new();
        // 0x165 every 10 ms for a second, a field changing in every one.
        let lines = (0..100).filter(|k| l.due(true, k * 10)).count() as u64;
        assert_eq!(lines, 1000 / GEAR_LOG_INTERVAL_MS);
    }

    #[test]
    fn clear_forgets_everything() {
        let mut t = GearTracker::new();
        t.receive(0x0FD, &gear_frame(2), 0);
        t.receive(0x165, &shift_frame(23, 0, 0x08), 0);
        t.clear();
        assert_eq!((t.gear(), t.stale_at()), (None, None));
        assert!(t.receive(0x0FD, &gear_frame(2), 10)); // first frame again
    }
}
