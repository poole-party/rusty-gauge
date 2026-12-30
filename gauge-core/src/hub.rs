//! The hub's rules: when it may transmit on each of its two buses.
//!
//! **Polling the mixture** ([`Poller`]) puts a request on the car's bus, which is otherwise only
//! listened to, so it runs only while all of these hold:
//! 1. A display asked for the mixture within the last [`REQUEST_HOLD_MS`]. Nobody looking at the
//!    gauge means nobody needs the traffic.
//! 2. The RPM frame is live. A quiet engine computer is asleep or off, and a request could keep it
//!    awake or wake it.
//! 3. No other tester has answered on 0x7E8 for [`TESTER_QUIET_MS`]. A scan tool and the hub
//!    would collide on every request, and the tool's session matters more than our gauge.
//! 4. No transmit failure since requests last started. An aborted send means the bus doesn't
//!    take our frames (no acknowledgment, or a fault), so polling stays off until requests stop
//!    for over [`REQUEST_HOLD_MS`] and start again, which is the gauge leaving the screen and
//!    returning.
//!
//! While those hold, a request goes out every [`POLL_PERIOD_MS`], and never sooner after the last,
//! even when polling stops and starts again in between. The AFR it yields is valid for
//! [`AFR_TIMEOUT_MS`] after the reply, and only while requests go on.
//!
//! **Listening first** ([`DisplayPort`]) guards against the display port being wired to the car's
//! bus by mistake, where its transmitting would break the car's bus. The display bus carries only
//! the displays' 0x620 request from the other side, so any other ID means the car. The port
//! transmits nothing until the car port has heard the RPM frame (otherwise a hub powered before
//! the engine computer talks would hear nothing and pass), then listens for [`LISTEN_FIRST_MS`]
//! more. Any foreign ID, at any time (while it waits and listens too), is proof it is on the
//! car's bus: refused for good.

use crate::{can, link, obd};

/// A request counts as recent while it's no older than this.
pub const REQUEST_HOLD_MS: u64 = 300;
/// Another tester's reply blocks polling for this long.
pub const TESTER_QUIET_MS: u64 = 10_000;
/// The time between requests.
pub const POLL_PERIOD_MS: u64 = 50;
/// A mixture reading is dropped this long after its reply.
pub const AFR_TIMEOUT_MS: u64 = 500;
/// How long the display port listens, with the car's RPM live, before it first transmits.
pub const LISTEN_FIRST_MS: u64 = 1_000;

/// The car-side hardware filter: the displays' frames in two groups, the second also passing the
/// OBD-II reply. The lights frame has little in common with the reply, so that group passes 512 IDs
/// (the first, 128). Other groupings pass a few fewer in all, but more of those an ND1 sends.
pub const CAR_FILTER_GROUPS: [&[u16]; 2] = [&[can::RPM_ID, can::COOLANT_ID, can::BARO_ID], &[can::MAP_ID, can::INTAKE_ID, can::LIGHTS_ID, obd::REPLY_ID]];
/// The display-side hardware filter: the request and the RPM frame (to notice the car's bus).
pub const DISPLAY_FILTER_GROUPS: [&[u16]; 2] = [&[link::REQUEST_ID], &[can::RPM_ID]];

/// Whether the hub may poll, and if not, why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollState {
    /// No display is asking.
    Idle,
    Polling,
    Blocked(Why),
}

/// Why polling is blocked while a display is asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The RPM frame isn't live.
    EngineQuiet,
    /// Another tester is talking to the engine computer.
    Tester,
    /// A request was aborted on the car's bus.
    TransmitFailed,
}

/// The polling rules. Feed it every relevant frame, call [`state`] or [`request_due`] often (at
/// least every 10 ms), and report an aborted send with [`transmit_failed`].
///
/// A time earlier than one already seen counts as age 0 rather than panicking.
///
/// [`state`]: Poller::state
/// [`request_due`]: Poller::request_due
/// [`transmit_failed`]: Poller::transmit_failed
pub struct Poller {
    request_ms: Option<u64>,
    rpm_ms: Option<u64>,
    tester_ms: Option<u64>,
    afr: Option<(f32, u64)>,
    failed: bool,
    next_request_ms: Option<u64>,
}

fn age(now_ms: u64, then_ms: Option<u64>) -> Option<u64> {
    then_ms.map(|t| now_ms.saturating_sub(t))
}

impl Poller {
    pub const fn new() -> Self {
        Poller { request_ms: None, rpm_ms: None, tester_ms: None, afr: None, failed: false, next_request_ms: None }
    }

    /// A display's request arrived on the display bus.
    pub fn request_seen(&mut self, now_ms: u64) {
        // Requests that start again after a pause clear a transmit failure.
        if !self.asking(now_ms) {
            self.failed = false;
        }
        self.request_ms = Some(now_ms);
    }

    /// Whether a display asked within the last [`REQUEST_HOLD_MS`].
    fn asking(&self, now_ms: u64) -> bool {
        age(now_ms, self.request_ms).is_some_and(|a| a <= REQUEST_HOLD_MS)
    }

    /// Feeds every data frame the car port hears. The RPM frame counts only with a valid value. A frame
    /// on [`obd::REPLY_ID`] is also returned, classified, for the stats.
    pub fn car_frame(&mut self, id: u16, data: &[u8], now_ms: u64) -> Option<obd::Reply> {
        if can::decode_rpm(id, data).is_some() {
            self.rpm_seen(now_ms);
        }
        (id == obd::REPLY_ID).then(|| self.reply(data, now_ms))
    }

    fn rpm_seen(&mut self, now_ms: u64) {
        self.rpm_ms = Some(now_ms);
    }

    pub fn rpm_live(&self, now_ms: u64) -> bool {
        age(now_ms, self.rpm_ms).is_some_and(|a| a < can::RPM_TIMEOUT_MS)
    }

    /// A mixture reply counts even if another tool asked for it; anything else marks another tester.
    fn reply(&mut self, data: &[u8], now_ms: u64) -> obd::Reply {
        let reply = obd::classify(data);
        match reply {
            obd::Reply::Mixture { afr } => self.afr = Some((afr, now_ms)),
            obd::Reply::Other => self.tester_ms = Some(now_ms),
        }
        reply
    }

    /// A request was aborted on the car's bus.
    pub fn transmit_failed(&mut self) {
        self.failed = true;
    }

    pub fn state(&self, now_ms: u64) -> PollState {
        if !self.asking(now_ms) {
            PollState::Idle
        } else if !self.rpm_live(now_ms) {
            PollState::Blocked(Why::EngineQuiet)
        } else if age(now_ms, self.tester_ms).is_some_and(|a| a < TESTER_QUIET_MS) {
            PollState::Blocked(Why::Tester)
        } else if self.failed {
            PollState::Blocked(Why::TransmitFailed)
        } else {
            PollState::Polling
        }
    }

    /// Whether a request should go out now: every [`POLL_PERIOD_MS`] while polling. The first goes as
    /// soon as polling starts, unless the last one before the pause was due less than that long ago.
    pub fn request_due(&mut self, now_ms: u64) -> bool {
        if self.state(now_ms) != PollState::Polling {
            return false;
        }
        if self.next_request_ms.is_some_and(|next| now_ms < next) {
            return false;
        }
        self.next_request_ms = Some(now_ms + POLL_PERIOD_MS);
        true
    }

    /// The last mixture reading, while it's fresh and requests go on.
    pub fn afr(&self, now_ms: u64) -> Option<f32> {
        let (afr, at_ms) = self.afr?;
        let fresh = now_ms.saturating_sub(at_ms) < AFR_TIMEOUT_MS;
        (fresh && self.asking(now_ms)).then_some(afr)
    }
}

/// Where the display port stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortState {
    /// Silent until the car's RPM frame is heard.
    WaitingForCar,
    /// The car is talking; listening for foreign IDs since `since_ms`.
    Listening { since_ms: u64 },
    /// The port may transmit.
    Transmitting,
    /// It saw a car ID: it's wired to the car's bus. Never transmits.
    Refused,
}

/// What a frame on the display port means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    /// A display's mixture request, for [`Poller::request_seen`]: exactly [`link::REQUEST`], with the
    /// port up. Before that, or once it's refused, no reading could reach a display.
    Request,
    /// The first frame only the car's bus carries: the port is now refused.
    CarFrame,
    /// Nothing to act on.
    Nothing,
}

/// The display port's listen-first check.
pub struct DisplayPort {
    state: PortState,
}

impl DisplayPort {
    pub const fn new() -> Self {
        DisplayPort { state: PortState::WaitingForCar }
    }

    /// A frame arrived on the display port: `id` is its ID, or `None` for an extended or remote
    /// frame, which the display bus never carries.
    pub fn frame(&mut self, id: Option<u16>, data: &[u8]) -> Heard {
        if id == Some(link::REQUEST_ID) {
            return if self.state == PortState::Transmitting && data == link::REQUEST { Heard::Request } else { Heard::Nothing };
        }
        match core::mem::replace(&mut self.state, PortState::Refused) {
            PortState::Refused => Heard::Nothing,
            _ => Heard::CarFrame,
        }
    }

    /// Advances the port. `car_rpm_live` is whether the car port hears the RPM frame.
    pub fn tick(&mut self, car_rpm_live: bool, now_ms: u64) -> PortState {
        self.state = match self.state {
            PortState::WaitingForCar if car_rpm_live => PortState::Listening { since_ms: now_ms },
            PortState::Listening { .. } if !car_rpm_live => PortState::WaitingForCar,
            PortState::Listening { since_ms } if now_ms.saturating_sub(since_ms) >= LISTEN_FIRST_MS => PortState::Transmitting,
            state => state,
        };
        self.state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIX: [u8; 8] = [0x06, 0x41, 0x34, 0x57, 0xA2, 0x7D, 0xB4, 0];
    const OTHER: [u8; 8] = [0x04, 0x41, 0x0C, 0x1A, 0xF8, 0, 0, 0];

    #[test]
    fn polls_only_with_a_recent_request_and_live_rpm() {
        let mut p = Poller::new();
        assert_eq!(p.state(0), PollState::Idle);
        p.request_seen(0);
        assert_eq!(p.state(0), PollState::Blocked(Why::EngineQuiet));
        p.rpm_seen(0);
        assert_eq!(p.state(0), PollState::Polling);
        assert_eq!(p.state(300), PollState::Polling);
        assert_eq!(p.state(301), PollState::Idle); // no request for over 300 ms
        p.request_seen(600);
        assert_eq!(p.state(600), PollState::Blocked(Why::EngineQuiet)); // RPM 600 ms old
    }

    #[test]
    fn requests_go_out_every_50_ms_while_polling() {
        let mut p = Poller::new();
        p.rpm_seen(0);
        p.request_seen(0);
        assert!(p.request_due(0));
        assert!(!p.request_due(49));
        assert!(p.request_due(50));
        assert!(!p.request_due(400)); // idle: no request since 0
    }

    #[test]
    fn a_quick_restart_keeps_requests_50_ms_apart() {
        let mut p = Poller::new();
        p.rpm_seen(0);
        p.request_seen(0);
        assert!(p.request_due(295));
        assert_eq!(p.state(301), PollState::Idle); // the gauge left the screen...
        p.request_seen(305); // ...and came back
        assert_eq!(p.state(305), PollState::Polling);
        assert!(!p.request_due(305) && !p.request_due(344));
        assert!(p.request_due(345));
        // After a longer pause the first request goes out at once.
        p.rpm_seen(700);
        assert_eq!(p.state(700), PollState::Idle);
        p.request_seen(700);
        assert!(p.request_due(700));
    }

    #[test]
    fn the_afr_follows_replies_and_clears() {
        let mut p = Poller::new();
        p.rpm_seen(0);
        p.request_seen(0);
        assert!(matches!(p.reply(&MIX, 10), obd::Reply::Mixture { .. }));
        assert!((p.afr(10).unwrap() - 10.06).abs() < 0.01);
        for t in [100, 200, 300, 400, 500] {
            p.request_seen(t);
        }
        assert!(p.afr(509).is_some());
        assert_eq!(p.afr(510), None); // 500 ms without a reply
        p.reply(&MIX, 520);
        assert!(p.afr(520).is_some());
        assert_eq!(p.afr(801), None); // requests stopped: the last was at 500
    }

    #[test]
    fn another_tester_blocks_polling_for_10_s() {
        let mut p = Poller::new();
        p.rpm_seen(1_000);
        p.reply(&OTHER, 1_000);
        for t in (1_000..11_000).step_by(100) {
            p.rpm_seen(t);
            p.request_seen(t);
            assert_eq!(p.state(t), PollState::Blocked(Why::Tester), "{t}");
        }
        p.rpm_seen(11_000);
        p.request_seen(11_000);
        assert_eq!(p.state(11_000), PollState::Polling);
    }

    #[test]
    fn a_transmit_failure_blocks_until_requests_pause() {
        let mut p = Poller::new();
        p.rpm_seen(0);
        p.request_seen(0);
        p.transmit_failed();
        for t in [100, 200, 300] {
            p.rpm_seen(t);
            p.request_seen(t);
            assert_eq!(p.state(t), PollState::Blocked(Why::TransmitFailed));
        }
        p.rpm_seen(601);
        assert_eq!(p.state(601), PollState::Idle); // requests paused for over 300 ms
        p.request_seen(700);
        p.rpm_seen(700);
        assert_eq!(p.state(700), PollState::Polling);
    }

    #[test]
    fn only_an_rpm_frame_with_a_valid_value_makes_the_rpm_live() {
        const RPM_3500: [u8; 8] = [0x0D, 0xAC, 0, 0, 0, 0, 0, 0];
        let mut p = Poller::new();
        assert_eq!(p.car_frame(can::RPM_ID, &[0xFF; 8], 0), None); // no valid value
        assert_eq!(p.car_frame(can::COOLANT_ID, &RPM_3500, 0), None);
        assert!(!p.rpm_live(0));
        assert_eq!(p.car_frame(can::RPM_ID, &RPM_3500, 0), None);
        assert!(p.rpm_live(0));
        assert_eq!(p.car_frame(obd::REPLY_ID, &OTHER, 0), Some(obd::Reply::Other));
    }

    #[test]
    fn only_the_exact_request_on_a_port_thats_up_counts() {
        let mut d = DisplayPort::new();
        let heard = |d: &mut DisplayPort, data: &[u8]| d.frame(Some(link::REQUEST_ID), data);
        assert_eq!(heard(&mut d, &link::REQUEST), Heard::Nothing); // waiting for the car
        d.tick(true, 0);
        assert_eq!(heard(&mut d, &link::REQUEST), Heard::Nothing); // listening
        d.tick(true, 1_000);
        assert_eq!(heard(&mut d, &link::REQUEST), Heard::Request);
        assert_eq!(heard(&mut d, &link::REQUEST[..7]), Heard::Nothing);
        assert_eq!(heard(&mut d, &[0x52, 0x47, 0x02, 0x01, 0, 0, 0, 0]), Heard::Nothing); // another version
        assert_eq!(d.frame(Some(can::RPM_ID), &[0; 8]), Heard::CarFrame);
        assert_eq!(heard(&mut d, &link::REQUEST), Heard::Nothing); // refused
    }

    #[test]
    fn time_going_backwards_does_not_panic() {
        let mut p = Poller::new();
        p.rpm_seen(1_000);
        p.request_seen(1_000);
        p.reply(&MIX, 1_000);
        assert_eq!(p.state(500), PollState::Polling);
        assert!(p.afr(500).is_some());
        assert!(p.rpm_live(500));
    }

    #[test]
    fn the_display_port_waits_for_the_car_then_listens_1_s() {
        let mut d = DisplayPort::new();
        assert_eq!(d.tick(false, 0), PortState::WaitingForCar);
        assert_eq!(d.tick(true, 100), PortState::Listening { since_ms: 100 });
        assert_eq!(d.tick(true, 1_099), PortState::Listening { since_ms: 100 });
        assert_eq!(d.tick(true, 1_100), PortState::Transmitting);
    }

    #[test]
    fn losing_the_car_while_listening_waits_again() {
        let mut d = DisplayPort::new();
        d.tick(true, 0);
        assert_eq!(d.tick(false, 500), PortState::WaitingForCar);
        assert_eq!(d.tick(true, 600), PortState::Listening { since_ms: 600 });
    }

    #[test]
    fn the_cars_frames_on_the_display_port_refuse_it_for_good() {
        for listening in [true, false] {
            let mut d = DisplayPort::new();
            d.tick(true, 0);
            if !listening {
                d.tick(true, 1_000);
            }
            assert_ne!(d.frame(Some(link::REQUEST_ID), &link::REQUEST), Heard::CarFrame);
            assert_eq!(d.frame(Some(can::RPM_ID), &[0; 8]), Heard::CarFrame);
            assert_eq!(d.frame(Some(can::RPM_ID), &[0; 8]), Heard::Nothing); // reported once
            assert_eq!(d.tick(true, 5_000), PortState::Refused);
        }
    }

    #[test]
    fn a_car_frame_before_the_car_is_heard_refuses_too() {
        // `None` is an extended or remote frame.
        for id in [Some(can::COOLANT_ID), None] {
            let mut d = DisplayPort::new();
            assert_eq!(d.frame(id, &[0; 8]), Heard::CarFrame);
            assert_eq!(d.tick(true, 0), PortState::Refused);
        }
    }

    #[test]
    fn the_hubs_filters_pass_what_each_port_needs() {
        for id in link::FORWARDED_IDS.into_iter().chain([obd::REPLY_ID]) {
            assert!(can::filter_passes(CAR_FILTER_GROUPS, id), "0x{id:03x} is filtered out");
        }
        assert_eq!(can::filter_counts(CAR_FILTER_GROUPS), [128, 512]);
        assert_eq!(can::filter_counts(DISPLAY_FILTER_GROUPS), [1, 1]);
    }
}
