//! Engine RPM, coolant temperature, manifold and barometric pressure (for
//! boost), and the manual gearbox's gear from the car's CAN bus, through the
//! ESP32-S3's built-in CAN controller (TWAI) and an external 3.3 V CAN
//! transceiver.
//!
//! The controller runs in listen-only mode: it never transmits, not even the
//! acknowledge bit, so it can't disturb the car's bus. The other nodes on the
//! bus acknowledge every frame anyway. Its transmit output isn't connected to
//! any pin; tie the transceiver's TXD to 3V3 so it stays recessive.
//!
//! Wiring (the receive pin is the board's choice; see its `main.rs`):
//! - the board's CAN receive pin: transceiver RXD.
//! - 3V3 / GND: transceiver supply.
//! - transceiver CAN-H / CAN-L: OBD-II pins 6 / 14. No termination resistor; the
//!   car's bus is already terminated.
//!
//! The decoding is in [`gauge_core::can`], and the gear's in [`gauge_core::gear`].

use embassy_time::{Duration, Instant, Timer, with_deadline};
use esp_hal::{
    Async,
    gpio::{InputPin, NoPin},
    peripherals::TWAI0,
    twai::{self, BaudRate, StandardId, TwaiConfiguration, TwaiMode, filter::DualStandardFilter},
};
use gauge_core::{app::Readings, can, gear::{GearTracker, LogThrottle}, sensor::Ema};
use log::{info, warn};

use crate::sensors;

const _: () = assert!(can::BITRATE == 500_000, "BaudRate below must match can::BITRATE");

/// RPM smoothing. The frames arrive every few milliseconds, so this only takes
/// the edge off the digit flicker; the bar still follows the engine closely.
const RPM_TAU_MS: f32 = 40.0;
/// Coolant temperature smoothing. The car sends whole °C (1.8 °F steps), so
/// this averages out a reading that flips between two neighboring values. The
/// temperature itself changes over many seconds.
const COOLANT_TAU_MS: f32 = 1000.0;
/// MAP smoothing. The frames arrive every 20 ms in whole kPa (about 0.15 psi),
/// so this blends the steps and still follows boost closely.
const MAP_TAU_MS: f32 = 80.0;
/// Barometric pressure smoothing. It arrives in 0.1 kPa steps and changes only
/// with the weather and the altitude.
const BARO_TAU_MS: f32 = 1000.0;

/// Starts the CAN controller, listening to the RPM, coolant, MAP and
/// barometric frames. The filter's masks also let through other IDs that
/// differ from a pair only where the pair differs (16 for RPM and coolant, 64
/// for MAP and barometric pressure, some of them busy); the decoders drop them.
/// One of those is 0x165, which carries the gear's neutral and reverse flags
/// (the gear number itself rides in the MAP frame).
pub fn start(twai0: TWAI0<'static>, rx: impl InputPin + 'static) -> twai::Twai<'static, Async> {
    // `new_no_transceiver` only differs from `new` in the pin setup: it puts a
    // pull-up on RX (so the bus reads idle, not noise, when nothing is plugged
    // in) and makes TX open-drain, which doesn't matter with no TX pin.
    let mut config = TwaiConfiguration::new_no_transceiver(twai0, rx, NoPin, BaudRate::B500K, TwaiMode::ListenOnly)
        .into_async();
    // Each part of the dual filter passes one pair of frames (data frames
    // only), under a mask that ignores the bits where the pair differs.
    let id = |raw| StandardId::new(raw).expect("11-bit id");
    let [(a1, b1), (a2, b2)] = can::FILTER_PAIRS;
    let (code1, mask1) = can::pair_filter(a1, b1);
    let (code2, mask2) = can::pair_filter(a2, b2);
    config.set_filter(DualStandardFilter::new_from_code_mask(
        id(code1),
        id(mask1),
        false,
        true,
        0,
        0,
        id(code2),
        id(mask2),
        false,
        true,
    ));
    config.start()
}

/// One value read off the bus: decoded, smoothed and published to the shared
/// readings, and cleared once its frames stop.
struct Signal {
    name: &'static str,
    id: u16,
    decode: fn(u16, &[u8]) -> Option<f32>,
    /// Puts the value in its field of the readings.
    store: fn(&mut Readings, Option<f32>),
    timeout: Duration,
    ema: Ema,
    /// When the last valid value arrived, while the reading is live.
    last_valid: Option<Instant>,
}

impl Signal {
    fn new(
        name: &'static str,
        id: u16,
        decode: fn(u16, &[u8]) -> Option<f32>,
        store: fn(&mut Readings, Option<f32>),
        timeout_ms: u64,
        tau_ms: f32,
    ) -> Self {
        Self { name, id, decode, store, timeout: Duration::from_millis(timeout_ms), ema: Ema::new(tau_ms), last_valid: None }
    }

    /// When the reading goes stale, while it is live.
    fn stale_at(&self) -> Option<Instant> {
        self.last_valid.map(|t| t + self.timeout)
    }

    /// Decodes a frame that arrived at `now`, publishing the value if the
    /// frame holds a valid one.
    fn receive(&mut self, id: u16, data: &[u8], now: Instant) {
        let Some(value) = (self.decode)(id, data) else { return };
        let dt = match self.last_valid {
            Some(t) => (now - t).as_millis(),
            None => {
                info!("CAN: receiving {} (0x{:03x})", self.name, self.id);
                0
            }
        };
        self.last_valid = Some(now);
        let value = self.ema.update(Some(value), dt as f32);
        sensors::update(|r| (self.store)(r, value));
    }

    /// Clears the reading if it has gone stale by `now`.
    fn expire(&mut self, now: Instant) {
        if self.stale_at().is_some_and(|t| now >= t) {
            warn!("CAN: no valid {} (0x{:03x}) for {} ms", self.name, self.id, self.timeout.as_millis());
            self.clear();
        }
    }

    fn clear(&mut self) {
        self.last_valid = None;
        self.ema.update(None, 0.0);
        sensors::update(|r| (self.store)(r, None));
    }
}

/// How often to check whether bus-off recovery has finished.
const BUS_OFF_POLL: Duration = Duration::from_millis(50);
/// With no reading live, how long to wait for a frame before checking for
/// bus-off.
const IDLE_CHECK: Duration = Duration::from_millis(500);

#[embassy_executor::task]
pub async fn can_task(mut twai: twai::Twai<'static, Async>) {
    let mut signals = [
        Signal::new("RPM", can::RPM_ID, can::decode_rpm, |r, v| r.rpm = v, can::RPM_TIMEOUT_MS, RPM_TAU_MS),
        Signal::new(
            "coolant temp",
            can::COOLANT_ID,
            can::decode_coolant_f,
            |r, v| r.coolant_f = v,
            can::COOLANT_TIMEOUT_MS,
            COOLANT_TAU_MS,
        ),
        Signal::new("MAP", can::MAP_ID, can::decode_map_kpa, |r, v| r.map_kpa = v, can::MAP_TIMEOUT_MS, MAP_TAU_MS),
        Signal::new(
            "barometric pressure",
            can::BARO_ID,
            can::decode_baro_kpa,
            |r, v| r.baro_kpa = v,
            can::BARO_TIMEOUT_MS,
            BARO_TAU_MS,
        ),
    ];
    let mut gear = GearTracker::new();
    let mut gear_log = LogThrottle::new();

    loop {
        // Wait until the first live reading would go stale. Frames without a
        // valid value don't extend that, so a stream of them can't keep an old
        // value up. With nothing live, wait IDLE_CHECK and then look for
        // bus-off: esp-hal 1.2.3 reports bus-off as a receive error, but a
        // missed report would otherwise leave the readings at "- -" for good,
        // since no frames arrive while bus-off.
        let deadline = signals
            .iter()
            .filter_map(Signal::stale_at)
            .chain(gear.stale_at().map(Instant::from_millis))
            .min()
            .unwrap_or_else(|| Instant::now() + IDLE_CHECK);
        let received = with_deadline(deadline, twai.receive_async()).await;
        let now = Instant::now();
        match received {
            Ok(Ok(frame)) => {
                if let twai::Id::Standard(id) = frame.identifier() {
                    for signal in &mut signals {
                        signal.receive(id.as_raw(), frame.data(), now);
                    }
                    receive_gear(&mut gear, &mut gear_log, id.as_raw(), frame.data(), now);
                }
            }
            // Bus-off, reported by the driver or found once the deadline passed.
            Ok(Err(twai::EspTwaiError::BusOff)) => {
                recover_from_bus_off(&mut twai, &mut signals, &mut gear).await;
                // Start over: the readings were cleared while recovering.
                continue;
            }
            Err(_) if twai.is_bus_off() => {
                recover_from_bus_off(&mut twai, &mut signals, &mut gear).await;
                continue;
            }
            // A garbled or overrun frame, or the deadline passed.
            Ok(Err(_)) | Err(_) => {}
        }
        for signal in &mut signals {
            signal.expire(now);
        }
        if gear.expire(now.as_millis()) {
            warn!("CAN: gear frames (0x0fd/0x165) stopped; gear now {:?}", gear.gear());
            sensors::update(|r| r.gear = gear.gear());
        }
    }
}

/// Feeds a frame that arrived at `now` to the gear tracker and publishes the
/// gear. Whenever one of the raw gear fields changes, logs them all (at most
/// one line every `GEAR_LOG_INTERVAL_MS`, see [`LogThrottle`]), so a drive
/// through the gears shows which signals follow the gearbox on this car.
fn receive_gear(gear: &mut GearTracker, log: &mut LogThrottle, id: u16, data: &[u8], now: Instant) {
    let changed = gear.receive(id, data, now.as_millis());
    if changed {
        sensors::update(|r| r.gear = gear.gear());
    }
    if !log.due(changed, now.as_millis()) {
        return;
    }
    let shift = gear.shift();
    info!(
        "CAN gear: {:?} | 0x0fd gear bits {:?} | 0x165 select {:?}, reverse bits {:?}, reverse select {:?}, clutch {:?}, ratio {:?}",
        gear.gear(),
        gear.number(),
        shift.map(|s| s.select),
        shift.map(|s| s.reverse_bits),
        shift.map(|s| s.reverse_select),
        shift.map(|s| s.clutch),
        shift.map(|s| s.ratio),
    );
}

/// Clears the readings, starts bus-off recovery once and waits for it to
/// finish, yielding to the other tasks meanwhile. Listen-only mode never
/// transmits, so this shouldn't happen, but `receive_async` fails immediately
/// for as long as it lasts.
async fn recover_from_bus_off(twai: &mut twai::Twai<'static, Async>, signals: &mut [Signal], gear: &mut GearTracker) {
    warn!("CAN bus-off; recovering");
    for signal in signals {
        signal.clear();
    }
    gear.clear();
    sensors::update(|r| r.gear = None);
    twai.initiate_recovery();
    while twai.is_bus_off() {
        Timer::after(BUS_OFF_POLL).await;
    }
    info!("CAN bus-off recovery complete");
}
