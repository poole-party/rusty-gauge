//! The display bus: the frames between the hub and the displays.
//!
//! The hub (an ESP32-C6 on the car's CAN bus) feeds the displays over a second bus. All
//! multi-byte values are big-endian, like Mazda's. None of these IDs appears in any Mazda source
//! collected, all are below the diagnostic range, and all already pass the displays' first
//! hardware filter group.
//!
//! | ID | Sender | Frame | Rate |
//! |---|---|---|---|
//! | 0x600 | hub | heartbeat | every 100 ms |
//! | 0x602 | hub | engine readings | every 50 ms |
//! | 0x604, 0x606 | hub | reserved: tire pressures | none |
//! | 0x620 | display | mixture request | every 100 ms while asking |
//!
//! The hub also forwards the car's frames the displays decode ([`FORWARDED_IDS`]).
//!
//! - Heartbeat: `52 47` ("RG"), the protocol version, a rolling counter, a status byte (for logs),
//!   then three zero bytes.
//! - Engine readings: oil temperature (`i16`, 0.1 °F, `7F FF` for no reading), air-fuel ratio
//!   (`u16`, 0.01 AFR, `FF FF` for no reading), then the reserved oil pressure and two reserved
//!   bytes, all `FF`.
//! - Mixture request: the fixed [`REQUEST`], the same bytes from every display, so two requests
//!   that collide on the bus are bit-identical and both succeed.
//!
//! A display that sees any ID outside [`allowed_on_display_bus`] is on the car's bus.

use crate::can;

// ---------------------------------------------------------------------------
// IDs, rates and constants.

/// The hub's heartbeat.
pub const HEARTBEAT_ID: u16 = 0x600;
/// The hub's engine readings.
pub const ENGINE_ID: u16 = 0x602;
/// Reserved for the hub's tire pressures.
pub const TIRE_IDS: [u16; 2] = [0x604, 0x606];
/// A display's mixture request.
pub const REQUEST_ID: u16 = 0x620;

/// The first two bytes of the hub's heartbeat and of a request: "RG".
pub const MAGIC: [u8; 2] = [0x52, 0x47];
/// The protocol version.
pub const VERSION: u8 = 1;

pub const HEARTBEAT_PERIOD_MS: u64 = 100;
pub const ENGINE_PERIOD_MS: u64 = 50;
pub const REQUEST_PERIOD_MS: u64 = 100;
/// With no engine frame for this long, its readings are treated as lost.
pub const ENGINE_TIMEOUT_MS: u64 = 500;

/// Heartbeat status bit 0: the car's RPM frame is live.
pub const STATUS_RPM_LIVE: u8 = 0x01;
/// Heartbeat status bit 1: the hub is polling the mixture.
pub const STATUS_POLLING: u8 = 0x02;

/// The mixture request every display sends: the magic, the version, then 1 (mixture).
pub const REQUEST: [u8; 8] = [MAGIC[0], MAGIC[1], VERSION, 0x01, 0, 0, 0, 0];

/// The car's frames the hub forwards to the displays: those the displays decode.
pub const FORWARDED_IDS: [u16; 5] = [can::RPM_ID, can::COOLANT_ID, can::MAP_ID, can::BARO_ID, can::INTAKE_ID];

/// Whether `id` can appear on the display bus. Any other ID means the display is on the car's bus.
pub fn allowed_on_display_bus(id: u16) -> bool {
    FORWARDED_IDS.contains(&id) || id == HEARTBEAT_ID || id == ENGINE_ID || TIRE_IDS.contains(&id) || id == REQUEST_ID
}

// ---------------------------------------------------------------------------
// The frames.

/// The hub's heartbeat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heartbeat {
    pub counter: u8,
    pub status: u8,
}

/// Why a frame on [`HEARTBEAT_ID`] isn't a valid heartbeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadHeartbeat {
    /// Fewer than 8 bytes.
    Length,
    /// The first two bytes aren't [`MAGIC`].
    Magic,
    /// The hub speaks another protocol version.
    Version(u8),
}

impl Heartbeat {
    pub const fn encode(&self) -> [u8; 8] {
        [MAGIC[0], MAGIC[1], VERSION, self.counter, self.status, 0, 0, 0]
    }

    /// Reads the first 8 bytes of `data`.
    pub fn decode(data: &[u8]) -> Result<Heartbeat, BadHeartbeat> {
        let &[m0, m1, version, counter, status, _, _, _, ..] = data else { return Err(BadHeartbeat::Length) };
        if [m0, m1] != MAGIC {
            return Err(BadHeartbeat::Magic);
        }
        if version != VERSION {
            return Err(BadHeartbeat::Version(version));
        }
        Ok(Heartbeat { counter, status })
    }
}

/// The hub's engine readings, each `None` for no reading.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EngineFrame {
    pub oil_temp_f: Option<f32>,
    pub afr: Option<f32>,
}

/// The oil temperature field's "no reading".
const OIL_NONE: i16 = 0x7FFF;
/// The air-fuel ratio field's "no reading".
const AFR_NONE: u16 = 0xFFFF;

impl EngineFrame {
    /// Readings past a field's range clamp short of its "no reading" value.
    pub fn encode(&self) -> [u8; 8] {
        let oil = match self.oil_temp_f {
            Some(f) => libm::roundf(f * 10.0).clamp(i16::MIN as f32, (OIL_NONE - 1) as f32) as i16,
            None => OIL_NONE,
        };
        let afr = match self.afr {
            Some(a) => libm::roundf(a * 100.0).clamp(0.0, (AFR_NONE - 1) as f32) as u16,
            None => AFR_NONE,
        };
        let [o0, o1] = oil.to_be_bytes();
        let [a0, a1] = afr.to_be_bytes();
        [o0, o1, a0, a1, 0xFF, 0xFF, 0xFF, 0xFF]
    }

    /// Reads the first 8 bytes of `data`.
    pub fn decode(data: &[u8]) -> Option<EngineFrame> {
        let &[o0, o1, a0, a1, _, _, _, _, ..] = data else { return None };
        let oil = i16::from_be_bytes([o0, o1]);
        let afr = u16::from_be_bytes([a0, a1]);
        Some(EngineFrame {
            oil_temp_f: (oil != OIL_NONE).then(|| oil as f32 / 10.0),
            afr: (afr != AFR_NONE).then(|| afr as f32 / 100.0),
        })
    }
}

// ---------------------------------------------------------------------------
// The display CAN task's decoders.

/// Oil temperature in °F from the hub's engine frame, if `id` is that frame and the field has a reading.
pub fn decode_oil_temp_f(id: u16, data: &[u8]) -> Option<f32> {
    if id != ENGINE_ID {
        return None;
    }
    EngineFrame::decode(data)?.oil_temp_f
}

/// Air-fuel ratio from the hub's engine frame, if `id` is that frame and the field has a reading.
pub fn decode_afr(id: u16, data: &[u8]) -> Option<f32> {
    if id != ENGINE_ID {
        return None;
    }
    EngineFrame::decode(data)?.afr
}

// ---------------------------------------------------------------------------
// The displays' rules: when a display may transmit.

/// Valid heartbeats in a row before the hub counts as present.
pub const PRESENT_AFTER: u8 = 3;
/// The most a heartbeat may trail the one before it and still extend the streak.
pub const HEARTBEAT_GAP_MS: u64 = 300;
/// The hub is lost once its last valid heartbeat is this old.
pub const HUB_LOST_MS: u64 = 1_000;
/// No transmitting this soon after the display boots. A TPS3840 holds the transceiver's Rs high
/// (standby: its driver off, its receiver on) for about 6.2 s after power-up, with a 10 µF CT
/// capacitor. Any request in that window fails, and the failure would latch until the gauge leaves
/// the screen. 8 s covers the hold, about 20 % capacitor tolerance and the bootloader's head start
/// on the app's clock. A change to the CT capacitor needs a change here.
pub const POWER_UP_HOLD_MS: u64 = 8_000;

/// What a frame or a tick changed, for the display's log and its gauge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    None,
    /// The third heartbeat in a row arrived.
    HubFound,
    /// A present hub sent no valid heartbeat for [`HUB_LOST_MS`], or one of another protocol version after the first.
    HubLost,
    /// The first heartbeat of another protocol version. It counts as absent; later ones report nothing.
    WrongVersion(u8),
    /// The first frame with an ID the display bus never carries: this is the car's bus.
    CarFramesSeen(u16),
}

/// Decides when a display may transmit, which is only to ask the hub for the mixture. A display
/// plugged into the car's own bus must never transmit, so every rule here errs towards silence:
///
/// - The hub must be present: [`PRESENT_AFTER`] valid heartbeats in a row, each within
///   [`HEARTBEAT_GAP_MS`] of the last, the latest less than [`HUB_LOST_MS`] old. The car sends no
///   heartbeat, so a display on the car's bus never gets this far. Time going backwards counts as
///   a lost hub.
/// - The car lock: any ID [`allowed_on_display_bus`] rejects means this is the car's bus. It is
///   checked on every frame before anything else and holds until the `DisplayLink` is dropped
///   (power-off), whatever the heartbeat says. It is a second lock, independent of the hub's own.
/// - Only while the mixture gauge is on screen, and with no failure since the gauge came up, or
///   since the hub last came back after going missing. After a send is aborted
///   ([`transmit_failed`]) it stays silent until the gauge leaves the screen and comes back, so a
///   flapping hub can't restart a failing transmitter. The one exception: a failure after the
///   hub's last valid heartbeat is cleared when the hub goes missing. The hub was already silent
///   then (rebooting, or browned out), so the send failed for want of a hub, not from the wiring.
///   A miswired D still latches: the heartbeats go on, so the hub never goes missing. The hub
///   must still come back (3 heartbeats) before anything is sent, under every other rule here.
/// - Not before [`POWER_UP_HOLD_MS`] after boot, while the transceiver can't transmit anyway.
/// - Another protocol version counts as absent: its frames can't be trusted.
///
/// [`transmit_failed`]: DisplayLink::transmit_failed
pub struct DisplayLink {
    /// Valid heartbeats in the current streak.
    streak: u8,
    /// When the last valid heartbeat arrived.
    last_heartbeat_ms: u64,
    present: bool,
    version_reported: bool,
    locked: bool,
    failed: bool,
    /// Whether the last failure came after the last valid heartbeat.
    failed_after_heartbeat: bool,
    /// The last answer of [`transmitting`](DisplayLink::transmitting).
    active: bool,
    next_request_ms: Option<u64>,
}

impl DisplayLink {
    pub fn new() -> Self {
        DisplayLink { streak: 0, last_heartbeat_ms: 0, present: false, version_reported: false, locked: false, failed: false, failed_after_heartbeat: false, active: false, next_request_ms: None }
    }

    /// Feeds every frame received. The car lock is checked first, whatever the frame.
    pub fn receive(&mut self, id: u16, data: &[u8], now_ms: u64) -> Event {
        if !allowed_on_display_bus(id) {
            let first = !self.locked;
            self.locked = true;
            return if first { Event::CarFramesSeen(id) } else { Event::None };
        }
        if id != HEARTBEAT_ID {
            return Event::None;
        }
        match Heartbeat::decode(data) {
            Ok(_) => {
                let in_a_row = self.streak > 0 && now_ms >= self.last_heartbeat_ms && now_ms - self.last_heartbeat_ms <= HEARTBEAT_GAP_MS;
                self.last_heartbeat_ms = now_ms;
                // A failure before this heartbeat happened with the hub there to acknowledge it.
                self.failed_after_heartbeat = false;
                if in_a_row {
                    self.streak = (self.streak + 1).min(PRESENT_AFTER);
                    if self.streak >= PRESENT_AFTER && !self.present {
                        self.present = true;
                        return Event::HubFound;
                    }
                    Event::None
                } else {
                    // A late heartbeat starts the count again. A present hub stays present until 1 s of silence.
                    self.streak = 1;
                    Event::None
                }
            }
            Err(BadHeartbeat::Version(v)) => {
                self.streak = 0;
                let was = self.drop_hub();
                if !self.version_reported {
                    self.version_reported = true;
                    Event::WrongVersion(v)
                } else if was {
                    Event::HubLost
                } else {
                    Event::None
                }
            }
            Err(_) => {
                self.streak = 0;
                Event::None
            }
        }
    }

    /// Call at least every 25 ms. Reports the hub lost once its last heartbeat is [`HUB_LOST_MS`] old.
    pub fn tick(&mut self, now_ms: u64) -> Event {
        if self.present && (now_ms < self.last_heartbeat_ms || now_ms - self.last_heartbeat_ms >= HUB_LOST_MS) {
            self.streak = 0;
            return self.lose();
        }
        Event::None
    }

    /// Drops the hub if it was present.
    fn lose(&mut self) -> Event {
        if self.drop_hub() { Event::HubLost } else { Event::None }
    }

    /// Marks the hub absent, and returns whether it was present. A present hub going missing clears
    /// a failure that came after its last heartbeat: the hub was already gone when that send failed.
    fn drop_hub(&mut self) -> bool {
        let was = core::mem::take(&mut self.present);
        if was && self.failed_after_heartbeat {
            self.failed = false;
            self.failed_after_heartbeat = false;
        }
        was
    }

    pub fn hub_present(&self) -> bool {
        self.present
    }

    pub fn car_locked(&self) -> bool {
        self.locked
    }

    /// Whether the controller may leave listen-only mode. Call it with whether the mixture gauge is
    /// on screen (false clears a transmit failure and the request schedule) and the time since boot.
    pub fn transmitting(&mut self, mixture_shown: bool, now_ms: u64) -> bool {
        if !mixture_shown {
            self.failed = false;
            self.next_request_ms = None;
        }
        self.active = now_ms >= POWER_UP_HOLD_MS && self.present && !self.locked && mixture_shown && !self.failed;
        if !self.active {
            self.next_request_ms = None;
        }
        self.active
    }

    /// Whether to send a request now: at once on starting to transmit, then every [`REQUEST_PERIOD_MS`].
    /// Only true while the last [`transmitting`](DisplayLink::transmitting) said yes, and the hub is
    /// still present, the car lock still open and the power-up hold over.
    pub fn request_due(&mut self, now_ms: u64) -> bool {
        if !(self.active && now_ms >= POWER_UP_HOLD_MS && self.present && !self.locked && !self.failed) {
            return false;
        }
        if self.next_request_ms.is_some_and(|next| now_ms < next) {
            return false;
        }
        self.next_request_ms = Some(now_ms.saturating_add(REQUEST_PERIOD_MS));
        true
    }

    /// A send was aborted (nobody acknowledged it). No more transmitting until the gauge leaves, or,
    /// if no valid heartbeat arrives before the hub goes missing, until the hub comes back.
    pub fn transmit_failed(&mut self) {
        self.failed = true;
        self.failed_after_heartbeat = true;
        self.active = false;
        self.next_request_ms = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heartbeat_bytes() {
        assert_eq!(Heartbeat { counter: 5, status: 0x03 }.encode(), [0x52, 0x47, 0x01, 0x05, 0x03, 0, 0, 0]);
        assert_eq!(Heartbeat::decode(&[0x52, 0x47, 0x01, 0xFF, 0x00, 0, 0, 0]), Ok(Heartbeat { counter: 0xFF, status: 0 }));
        assert_eq!(Heartbeat::decode(&[0x52, 0x47, 0x01, 0, 0, 0, 0]), Err(BadHeartbeat::Length));
        assert_eq!(Heartbeat::decode(&[0x52, 0x48, 0x01, 0, 0, 0, 0, 0]), Err(BadHeartbeat::Magic));
        assert_eq!(Heartbeat::decode(&[0x52, 0x47, 0x02, 0, 0, 0, 0, 0]), Err(BadHeartbeat::Version(2)));
    }

    #[test]
    fn engine_frame_bytes() {
        let f = EngineFrame { oil_temp_f: Some(212.0), afr: Some(14.7) };
        assert_eq!(f.encode(), [0x08, 0x48, 0x05, 0xBE, 0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(EngineFrame::decode(&f.encode()), Some(f));
        assert_eq!(EngineFrame::decode(&[0x08, 0x48, 0x05, 0xBE, 0xFF, 0xFF, 0xFF]), None); // 7 bytes
    }

    #[test]
    fn engine_frame_round_trips_negative_and_missing() {
        for (oil, afr) in [(Some(-20.5), None), (None, Some(29.4)), (None, None), (Some(-40.0), Some(10.06))] {
            let back = EngineFrame::decode(&EngineFrame { oil_temp_f: oil, afr }.encode()).unwrap();
            assert_eq!(back.oil_temp_f.map(|v| (v * 10.0).round()), oil.map(|v| (v * 10.0).round()));
            assert_eq!(back.afr.map(|v| (v * 100.0).round()), afr.map(|v| (v * 100.0).round()));
        }
        assert_eq!(EngineFrame { oil_temp_f: Some(-20.5), afr: None }.encode()[..4], [0xFF, 0x33, 0xFF, 0xFF]);
        // Readings past the field's range clamp short of the "no reading" value.
        assert_eq!(EngineFrame { oil_temp_f: Some(5000.0), afr: Some(900.0) }.encode()[..4], [0x7F, 0xFE, 0xFF, 0xFE]);
    }

    #[test]
    fn the_request_and_the_display_bus_ids() {
        assert_eq!(REQUEST, [0x52, 0x47, 0x01, 0x01, 0, 0, 0, 0]);
        for id in FORWARDED_IDS.into_iter().chain([HEARTBEAT_ID, ENGINE_ID, 0x604, 0x606, REQUEST_ID]) {
            assert!(allowed_on_display_bus(id), "0x{id:03x}");
        }
        // The other IDs an ND1's filter lets through.
        for id in [0x200, 0x240, 0x340, 0x342, 0x4FE, 0x7E8] {
            assert!(!allowed_on_display_bus(id), "0x{id:03x}");
        }
        // The odd IDs between the hub's latch the car lock too.
        for id in [0x601, 0x603, 0x605] {
            assert!(!allowed_on_display_bus(id), "0x{id:03x}");
        }
        // The CAN tasks pass this for an extended or remote frame, which must latch the car lock.
        assert!(!allowed_on_display_bus(u16::MAX));
    }

    #[test]
    fn the_signal_decoders_check_the_id_and_the_field() {
        let frame = EngineFrame { oil_temp_f: Some(-20.5), afr: None }.encode();
        assert_eq!(decode_oil_temp_f(ENGINE_ID, &frame), Some(-20.5));
        assert_eq!(decode_afr(ENGINE_ID, &frame), None);
        let frame = EngineFrame { oil_temp_f: None, afr: Some(14.7) }.encode();
        assert_eq!(decode_oil_temp_f(ENGINE_ID, &frame), None);
        assert_eq!(decode_afr(ENGINE_ID, &frame), Some(14.7));
        assert_eq!(decode_afr(HEARTBEAT_ID, &frame), None);
        assert_eq!(decode_oil_temp_f(0x604, &frame), None);
    }

    const HB: [u8; 8] = Heartbeat { counter: 0, status: 0 }.encode();

    fn hb(l: &mut DisplayLink, t: u64) -> Event {
        l.receive(HEARTBEAT_ID, &HB, t)
    }

    /// The start of the transmit tests' timelines: the end of the power-up hold.
    const T0: u64 = POWER_UP_HOLD_MS;

    #[test]
    fn the_hub_is_present_after_three_heartbeats_in_a_row() {
        let mut l = DisplayLink::new();
        assert_eq!(hb(&mut l, 0), Event::None);
        assert_eq!(hb(&mut l, 100), Event::None);
        assert!(!l.hub_present());
        assert_eq!(hb(&mut l, 200), Event::HubFound);
        assert!(l.hub_present());
    }

    #[test]
    fn a_gap_over_300_ms_starts_the_count_again() {
        let mut l = DisplayLink::new();
        hb(&mut l, 0);
        hb(&mut l, 100);
        hb(&mut l, 401); // 301 ms after the last
        hb(&mut l, 500);
        assert!(!l.hub_present());
        assert_eq!(hb(&mut l, 600), Event::HubFound);
    }

    #[test]
    fn a_gap_of_exactly_300_ms_keeps_the_count() {
        let mut l = DisplayLink::new();
        hb(&mut l, 0);
        hb(&mut l, 300);
        assert_eq!(hb(&mut l, 600), Event::HubFound);
    }

    #[test]
    fn a_gap_over_300_ms_keeps_a_present_hub_present() {
        let mut l = DisplayLink::new();
        for t in [0, 100, 200] { hb(&mut l, T0 + t); }
        assert_eq!(l.tick(T0 + 599), Event::None);
        assert_eq!(hb(&mut l, T0 + 600), Event::None); // 400 ms gap
        assert!(l.hub_present() && l.transmitting(true, T0 + 600));
        // bad frames break the streak silently too
        l.receive(HEARTBEAT_ID, &HB[..7], T0 + 700);
        assert!(l.hub_present());
        // but the 1 s rule still applies, from the last valid heartbeat
        assert_eq!(l.tick(T0 + 1_600), Event::HubLost);
    }

    #[test]
    fn a_later_wrong_version_reports_a_present_hub_lost() {
        let mut l = DisplayLink::new();
        let v2 = [0x52, 0x47, 0x02, 0, 0, 0, 0, 0];
        for t in [0, 100, 200] { hb(&mut l, t); }
        assert_eq!(l.receive(HEARTBEAT_ID, &v2, 300), Event::WrongVersion(2));
        for t in [400, 500, 600] { hb(&mut l, t); }
        assert!(l.hub_present());
        assert_eq!(l.receive(HEARTBEAT_ID, &v2, 700), Event::HubLost);
        assert!(!l.hub_present());
    }

    #[test]
    fn the_hub_is_lost_after_1_s_without_a_heartbeat() {
        let mut l = DisplayLink::new();
        for t in [0, 100, 200] { hb(&mut l, t); }
        assert_eq!(l.tick(1_199), Event::None);
        assert_eq!(l.tick(1_200), Event::HubLost);
        assert!(!l.hub_present());
        assert_eq!(l.tick(1_300), Event::None); // once
        // the count starts over
        hb(&mut l, 1_400);
        hb(&mut l, 1_500);
        assert!(!l.hub_present());
        assert_eq!(hb(&mut l, 1_600), Event::HubFound);
    }

    #[test]
    fn time_going_backwards_is_never_present() {
        let mut l = DisplayLink::new();
        for t in [1_000, 1_100, 1_200] { hb(&mut l, t); }
        assert_eq!(l.tick(500), Event::HubLost);
        assert!(!l.hub_present());
        let mut l = DisplayLink::new();
        for t in [1_000, 1_100] { hb(&mut l, t); }
        assert_eq!(hb(&mut l, 900), Event::None);
        assert!(!l.hub_present());
    }

    #[test]
    fn bad_heartbeats_dont_count() {
        let mut l = DisplayLink::new();
        for t in [0, 100, 200] {
            l.receive(HEARTBEAT_ID, &[0x52, 0x48, 1, 0, 0, 0, 0, 0], t);
            l.receive(HEARTBEAT_ID, &HB[..7], t);
            l.receive(ENGINE_ID, &HB, t);
        }
        assert!(!l.hub_present());
    }

    #[test]
    fn another_protocol_version_counts_as_absent_and_is_reported_once() {
        let mut l = DisplayLink::new();
        for t in [0, 100, 200] { hb(&mut l, t); }
        let v2 = [0x52, 0x47, 0x02, 0, 0, 0, 0, 0];
        assert_eq!(l.receive(HEARTBEAT_ID, &v2, 300), Event::WrongVersion(2));
        assert!(!l.hub_present());
        assert_eq!(l.receive(HEARTBEAT_ID, &v2, 400), Event::None);
    }

    #[test]
    fn counter_wrap_and_status_bits_dont_matter() {
        let mut l = DisplayLink::new();
        for (t, counter, status) in [(0, 254, 0x00), (100, 255, 0x03), (200, 0, 0xFF)] {
            l.receive(HEARTBEAT_ID, &Heartbeat { counter, status }.encode(), t);
        }
        assert!(l.hub_present());
    }

    #[test]
    fn a_foreign_id_locks_out_transmitting_for_good() {
        let mut l = DisplayLink::new();
        for t in [0, 100, 200] { hb(&mut l, T0 + t); }
        assert_eq!(l.receive(0x200, &[0; 8], T0 + 250), Event::CarFramesSeen(0x200));
        assert_eq!(l.receive(0x4FE, &[0; 8], T0 + 260), Event::None); // reported once
        for t in [300, 400, 500] { hb(&mut l, T0 + t); }
        assert!(l.car_locked() && !l.transmitting(true, T0 + 500));
    }

    #[test]
    fn a_foreign_id_stops_requests_already_going_out() {
        let mut l = DisplayLink::new();
        for t in [0, 100, 200] { hb(&mut l, T0 + t); }
        assert!(l.transmitting(true, T0 + 200) && l.request_due(T0 + 200));
        l.receive(0x340, &[0; 8], T0 + 210);
        assert!(!l.request_due(T0 + 400));
    }

    #[test]
    fn the_display_bus_ids_dont_lock() {
        let mut l = DisplayLink::new();
        for id in FORWARDED_IDS.into_iter().chain([HEARTBEAT_ID, ENGINE_ID, 0x604, 0x606, REQUEST_ID]) {
            assert_eq!(l.receive(id, &[0; 8], 0), Event::None);
        }
        assert!(!l.car_locked());
    }

    #[test]
    fn transmits_only_with_the_hub_present_and_the_mixture_shown() {
        let mut l = DisplayLink::new();
        for t in [0, 100, 200] { hb(&mut l, T0 + t); }
        assert!(l.transmitting(true, T0 + 200));
        assert!(!l.transmitting(false, T0 + 200));
        l.tick(T0 + 1_300);
        assert!(!l.transmitting(true, T0 + 1_300));
    }

    #[test]
    fn no_heartbeat_no_transmit_even_with_mixture_shown() {
        let mut l = DisplayLink::new();
        for (t, id) in [(0, can::RPM_ID), (10, can::MAP_ID), (20, can::COOLANT_ID)] {
            l.receive(id, &[0; 8], T0 + t);
        }
        assert!(!l.transmitting(true, T0 + 30));
        assert!(!l.request_due(T0 + 30));
    }

    #[test]
    fn requests_go_out_every_100_ms_while_transmitting() {
        let mut l = DisplayLink::new();
        for t in [0, 100, 200] { hb(&mut l, T0 + t); }
        assert!(l.transmitting(true, T0 + 200));
        assert!(l.request_due(T0 + 200));
        assert!(!l.request_due(T0 + 299));
        assert!(l.request_due(T0 + 300));
    }

    #[test]
    fn a_failure_with_heartbeats_after_it_clears_only_when_the_gauge_leaves() {
        let mut l = DisplayLink::new();
        for t in [0, 100, 200] { hb(&mut l, T0 + t); }
        assert!(l.transmitting(true, T0 + 200));
        l.transmit_failed();
        assert!(!l.transmitting(true, T0 + 200));
        hb(&mut l, T0 + 300); // the hub was still there: the wiring, not the hub
        assert_eq!(l.tick(T0 + 1_300), Event::HubLost); // the hub lost...
        for t in [1_400, 1_500, 1_600] { hb(&mut l, T0 + t); } // ...and found again
        assert!(!l.transmitting(true, T0 + 1_600));
        assert!(!l.transmitting(false, T0 + 1_600)); // the gauge leaves
        assert!(l.transmitting(true, T0 + 1_600)); // and comes back
    }

    #[test]
    fn a_failure_while_heartbeats_keep_arriving_stays_latched() {
        // A miswired D: the hub is there, but nothing this display sends gets out.
        let mut l = DisplayLink::new();
        for t in [0, 100, 200] { hb(&mut l, T0 + t); }
        assert!(l.transmitting(true, T0 + 200) && l.request_due(T0 + 200));
        l.transmit_failed();
        for t in (300..5_000).step_by(100) {
            hb(&mut l, T0 + t);
            assert_eq!(l.tick(T0 + t), Event::None, "at {t} ms");
            assert!(!l.transmitting(true, T0 + t) && !l.request_due(T0 + t), "at {t} ms");
        }
    }

    #[test]
    fn a_failure_after_the_last_heartbeat_clears_when_the_hub_is_lost() {
        // The hub reboots while this display asks: its next request goes unacknowledged.
        let mut l = DisplayLink::new();
        for t in [0, 100, 200] { hb(&mut l, T0 + t); }
        assert!(l.transmitting(true, T0 + 200) && l.request_due(T0 + 200));
        assert!(l.request_due(T0 + 300));
        l.transmit_failed();
        for t in [300, 600, 1_199] {
            assert_eq!(l.tick(T0 + t), Event::None);
            assert!(!l.transmitting(true, T0 + t) && !l.request_due(T0 + t), "at {t} ms");
        }
        assert_eq!(l.tick(T0 + 1_200), Event::HubLost);
        assert!(!l.transmitting(true, T0 + 1_200) && !l.request_due(T0 + 1_200)); // no hub, no requests
        // The hub back: 3 heartbeats, with the gauge still up.
        hb(&mut l, T0 + 2_700);
        hb(&mut l, T0 + 2_800);
        assert!(!l.transmitting(true, T0 + 2_800) && !l.request_due(T0 + 2_800));
        assert_eq!(hb(&mut l, T0 + 2_900), Event::HubFound);
        assert!(l.transmitting(true, T0 + 2_900));
        assert!(l.request_due(T0 + 2_900));
        // Every other rule still applies.
        assert!(!l.transmitting(false, T0 + 3_000) && !l.request_due(T0 + 3_000));
    }

    #[test]
    fn a_wrong_version_dropping_the_hub_clears_a_failure_after_its_last_heartbeat_too() {
        // A hub reflashed with another protocol version: it went missing, then came back unusable.
        let v2 = [0x52, 0x47, 0x02, 0, 0, 0, 0, 0];
        let mut l = DisplayLink::new();
        for t in [0, 100, 200] { hb(&mut l, T0 + t); }
        assert!(l.transmitting(true, T0 + 200));
        l.transmit_failed();
        assert_eq!(l.receive(HEARTBEAT_ID, &v2, T0 + 900), Event::WrongVersion(2));
        assert!(!l.transmitting(true, T0 + 900) && !l.request_due(T0 + 900)); // no hub, no requests
        for t in [1_000, 1_100, 1_200] { hb(&mut l, T0 + t); }
        assert!(l.transmitting(true, T0 + 1_200));
    }

    #[test]
    fn a_failure_cleared_by_a_lost_hub_doesnt_open_the_car_lock() {
        let mut l = DisplayLink::new();
        for t in [0, 100, 200] { hb(&mut l, T0 + t); }
        assert!(l.transmitting(true, T0 + 200));
        l.transmit_failed();
        assert_eq!(l.tick(T0 + 1_200), Event::HubLost);
        assert_eq!(l.receive(0x4FE, &[0; 8], T0 + 1_300), Event::CarFramesSeen(0x4FE));
        for t in [1_400, 1_500, 1_600] { hb(&mut l, T0 + t); }
        assert!(l.hub_present() && l.car_locked());
        assert!(!l.transmitting(true, T0 + 1_600) && !l.request_due(T0 + 1_600));
    }

    #[test]
    fn a_failure_cleared_by_a_lost_hub_doesnt_bypass_the_power_up_hold() {
        // A failure reported before the hold ends (the firmware can't send then, but the link
        // mustn't rely on that), and the hub lost and found again, all inside the hold.
        let mut l = DisplayLink::new();
        for t in [1_000, 1_100, 1_200] { hb(&mut l, t); }
        l.transmit_failed();
        assert_eq!(l.tick(2_200), Event::HubLost);
        for t in (2_300..POWER_UP_HOLD_MS).step_by(100) {
            hb(&mut l, t);
            assert!(!l.transmitting(true, t) && !l.request_due(t), "at {t} ms");
        }
        assert!(l.hub_present());
        hb(&mut l, POWER_UP_HOLD_MS);
        assert!(l.transmitting(true, POWER_UP_HOLD_MS) && l.request_due(POWER_UP_HOLD_MS));
    }

    #[test]
    fn nothing_goes_out_during_the_power_up_hold() {
        let mut l = DisplayLink::new();
        for t in [300, 200, 100] { hb(&mut l, POWER_UP_HOLD_MS - t); }
        assert!(l.hub_present());
        assert!(!l.transmitting(true, POWER_UP_HOLD_MS - 1));
        assert!(!l.request_due(POWER_UP_HOLD_MS - 1));
        assert!(l.transmitting(true, POWER_UP_HOLD_MS));
        // request_due checks the hold itself too
        assert!(!l.request_due(POWER_UP_HOLD_MS - 1));
        assert!(l.request_due(POWER_UP_HOLD_MS));
    }

    #[test]
    fn a_hub_found_during_the_hold_gets_requests_once_it_ends() {
        let mut l = DisplayLink::new();
        // The mixture gauge up from boot, the hub found at 200 ms and kept by its heartbeats.
        for t in (0..POWER_UP_HOLD_MS).step_by(100) {
            hb(&mut l, t);
            assert_eq!(l.tick(t), Event::None);
            assert!(!l.transmitting(true, t) && !l.request_due(t), "at {t} ms");
        }
        assert!(l.hub_present());
        hb(&mut l, POWER_UP_HOLD_MS);
        // No gauge switch needed: the hold latches nothing.
        assert!(l.transmitting(true, POWER_UP_HOLD_MS));
        assert!(l.request_due(POWER_UP_HOLD_MS));
    }
}
