//! Engine RPM, coolant and intake air temperature, and manifold and
//! barometric pressure (for boost) from the car's frames, and the oil
//! temperature and the air-fuel ratio from the hub's, through the ESP32-S3's
//! built-in CAN controller (TWAI) and an external 3.3 V CAN transceiver.
//!
//! A display works on either bus with the same firmware: the car's own, or the
//! hub's display bus, which carries the car's frames the gauges use and the
//! hub's own ([`gauge_core::link`]). The wiring differs: on the car's bus the
//! transceiver's Rs needs the power-up hold (below), and a display without it
//! must never be plugged into the car.
//!
//! The controller runs in listen-only mode: it never transmits, not even the
//! acknowledge bit, so it can't disturb the car's bus. It leaves listen-only
//! mode only to ask the hub for the mixture, and only while
//! [`DisplayLink`] allows it:
//! - the hub is present: 3 valid heartbeats in a row, the last under 1 s old.
//!   The car sends no heartbeat, so plugged into the car a display never gets
//!   this far.
//! - no frame has arrived that the display bus never carries (any other ID, or
//!   an extended or remote frame). One means this is the car's bus, and the
//!   display stays silent until power-off.
//! - the mixture gauge is on screen, not in demo mode, and no request has
//!   failed since it came up, or since the hub last came back after going
//!   missing.
//! - 8 s have passed since boot, so the transceiver's power-up hold (below) is
//!   over: a request during it would fail, and stop requests until the gauge
//!   comes back.
//! - the board has a transmit pin (the 2.1" built with `uart-log` has none).
//!
//! Then it runs in normal mode and sends the mixture request every 100 ms. A
//! request that fails (no acknowledgment, bus-off, or not sent within 50 ms)
//! stops them until the mixture gauge leaves the screen and comes back. If no
//! heartbeat arrives after the failure, the hub had already gone (it rebooted
//! or browned out): the failure clears when the hub is lost, and requests
//! start again once it is found. Out of normal mode, the controller is rebuilt
//! listen-only and the transmit pin made a plain input again: esp-hal's TWAI
//! driver keeps it even once dropped.
//!
//! A board whose log goes out on the transceiver's D (the 2.1" built with
//! `uart-log`, bench only) hands that pin over as [`CanPins::log_tx`]. The
//! first frame received means the transceiver is on a bus, and the pin comes
//! off UART0 at once, a plain input like the transmit pin out of normal mode.
//! Without the transceiver's power-up hold (below), or on a bus that only wakes
//! after it, the bus still gets the log text until its first frame.
//!
//! Wiring (the pins are the board's choice; see its `main.rs`):
//! - the board's CAN receive pin: transceiver R (RXD).
//! - the board's CAN transmit pin: transceiver D (TXD), with a 4.7 kΩ pull-up
//!   from D to 3V3. The pin is an input except in normal mode, so the pull-up
//!   holds D recessive at power-up, through boot and while listening.
//! - transceiver Rs: behind the hub, as built (the module's 10 kΩ to GND); the
//!   hub alone is on the car's bus, so the boot ROM's output and any pin glitch
//!   reach only the display bus. Straight on the car's bus, a wire added to the
//!   module, driven by a TPS3840PH29 supervisor on 3V3 (push-pull, active high;
//!   MR to 3V3, 6.8 µF on CT). It holds the transceiver in standby, its driver
//!   off, for about 4 s after power-up, through the boot ROM's output and any
//!   pin glitch. The receiver still works in standby.
//! - 3V3 / GND: transceiver supply.
//! - transceiver CAN-H / CAN-L: OBD-II pins 6 / 14, or the display bus. Never a
//!   120 Ω termination inside a display: the car's bus is already terminated,
//!   and the display bus is terminated at the hub and at its far end.
//!
//! The decoding and the rules for transmitting are in [`gauge_core::can`] and
//! [`gauge_core::link`].

use core::sync::atomic::{AtomicBool, Ordering};

use embassy_time::{Duration, Instant, Timer, with_deadline, with_timeout};
use esp_hal::{
    Async,
    gpio::{AnyPin, Flex, Input, InputConfig, NoPin, Pull},
    peripherals::TWAI0,
    twai::{self, BaudRate, EspTwaiFrame, StandardId, Twai, TwaiConfiguration, TwaiMode, filter::DualStandardFilter},
};
use gauge_core::{
    app::Readings,
    can,
    link::{self, DisplayLink, Event},
    sensor::Ema,
};
use log::{info, warn};

use crate::sensors;

const _: () = assert!(can::BITRATE == 500_000, "BaudRate below must match can::BITRATE");

/// The pins the CAN task takes.
pub struct CanPins {
    pub twai: TWAI0<'static>,
    /// To the transceiver's R.
    pub rx: AnyPin<'static>,
    /// To the transceiver's D, on a board that may transmit.
    pub tx: Option<AnyPin<'static>>,
    /// The transmit pin's name, for the log.
    pub tx_name: &'static str,
    /// The transceiver's D while it carries the log (UART0's transmit pin on
    /// the 2.1" built with `uart-log`), otherwise `None`. The first frame
    /// received takes it off UART0 for good.
    pub log_tx: Option<AnyPin<'static>>,
}

/// Whether the mixture gauge is on screen and not in demo mode. The frame loop
/// writes it every pass.
pub static MIXTURE_SHOWN: AtomicBool = AtomicBool::new(false);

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
/// Intake air temperature smoothing. It arrives in whole °C (1.8 °F steps)
/// about 10 times a second; this blends the steps but still follows charge
/// air temperature, which can climb within seconds during a pull.
const INTAKE_TAU_MS: f32 = 500.0;
/// The hub's readings come already filtered, in 0.1 °F and 0.01 AFR steps.
const HUB_TAU_MS: f32 = 0.0;

/// The longest the task sleeps between looks at the link and the mode: the
/// link wants a tick at least every 25 ms.
const TICK: Duration = Duration::from_millis(25);
/// How long a request may take to go out before it counts as failed.
const SEND_TIMEOUT: Duration = Duration::from_millis(50);

/// Starts the controller on reborrowed pins: in normal mode on `tx`, or
/// listen-only with its transmit output on no pin. Either way it listens to
/// the RPM, coolant, barometric, MAP and intake air temperature frames and the
/// hub's. The filter's masks also let through other IDs that differ from a
/// group only where the group differs (128 for RPM, coolant, barometric
/// pressure and the hub's frames, 16 for MAP and intake air temperature, some
/// of them busy); the decoders drop them.
fn start<'a>(twai: TWAI0<'a>, rx: AnyPin<'a>, tx: Option<AnyPin<'a>>) -> Twai<'a, Async> {
    let config = match tx {
        Some(tx) => TwaiConfiguration::new(twai, rx, tx, BaudRate::B500K, TwaiMode::Normal),
        // `new_no_transceiver` only differs from `new` in the pin setup: it puts a
        // pull-up on RX (so the bus reads idle, not noise, when nothing is plugged
        // in) and makes TX open-drain, which doesn't matter with no TX pin.
        None => TwaiConfiguration::new_no_transceiver(twai, rx, NoPin, BaudRate::B500K, TwaiMode::ListenOnly),
    };
    let mut config = config.into_async();
    // Each part of the dual filter passes one group of frames (data frames
    // only), under a mask that ignores the bits where the group differs.
    let id = |raw| StandardId::new(raw).expect("11-bit id");
    let [g1, g2] = can::FILTER_GROUPS;
    let (code1, mask1) = can::group_filter(g1);
    let (code2, mask2) = can::group_filter(g2);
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

/// Takes the transmit pin off the controller: a plain input with its output
/// off, so the 4.7 kΩ pull-up holds D recessive. The chip's own pull-up goes
/// on too, a second one that still holds D recessive if the resistor is
/// missing. esp-hal's TWAI driver never lets go of the pin, not even when
/// dropped, so this follows every normal-mode controller.
///
/// It also sets the pin's output latch high (recessive): starting a normal-mode
/// controller turns the pin's output on just before connecting the controller
/// to it, and in between the pin drives that latch, which starts low.
fn release(tx: &mut AnyPin<'_>) {
    // `Flex::new` turns the output off before anything else.
    Flex::new(tx.reborrow()).set_high();
    let _ = Input::new(tx.reborrow(), InputConfig::default().with_pull(Pull::Up));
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

    /// Whether the reading is live (published and not yet stale).
    fn live(&self) -> bool {
        self.last_valid.is_some()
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

/// Reads the car's frames and the hub's, and asks the hub for the mixture
/// while the link allows it (see the module doc).
#[embassy_executor::task]
pub async fn can_task(mut pins: CanPins) {
    // Before anything else, so D stays recessive whatever the pin was doing.
    if let Some(tx) = &mut pins.tx {
        release(tx);
    }
    let has_tx = pins.tx.is_some();

    let mut car = [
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
        Signal::new(
            "intake air temp",
            can::INTAKE_ID,
            can::decode_intake_f,
            |r, v| r.intake_f = v,
            can::INTAKE_TIMEOUT_MS,
            INTAKE_TAU_MS,
        ),
    ];
    // Fed only while the hub is present, and cleared whenever it isn't.
    let mut hub = [
        Signal::new(
            "oil temp (hub)",
            link::ENGINE_ID,
            link::decode_oil_temp_f,
            |r, v| r.oil_temp_f = v,
            link::ENGINE_TIMEOUT_MS,
            HUB_TAU_MS,
        ),
        Signal::new("mixture (hub)", link::ENGINE_ID, link::decode_afr, |r, v| r.afr = v, link::ENGINE_TIMEOUT_MS, HUB_TAU_MS),
    ];

    let request = EspTwaiFrame::new(StandardId::new(link::REQUEST_ID).expect("11-bit id"), &link::REQUEST).expect("8 bytes");
    let mut link = DisplayLink::new();
    let mut can = start(pins.twai.reborrow(), pins.rx.reborrow(), None);
    // Whether `can` is in normal mode.
    let mut normal = false;

    loop {
        // Wait for a frame, until the first live reading would go stale, or
        // for TICK at most. Frames without a valid value don't extend a
        // reading, so a stream of them can't keep an old value up.
        let deadline = car.iter().chain(&hub).filter_map(Signal::stale_at).fold(Instant::now() + TICK, Ord::min);
        let received = with_deadline(deadline, can.receive_async()).await;
        // A frame of any kind means the transceiver is on a bus: a board whose
        // log goes out on D takes the pin off UART0 before anything else, so
        // no more log text reaches the bus. Anything logged after goes nowhere.
        if matches!(received, Ok(Ok(_)))
            && let Some(mut pin) = pins.log_tx.take()
        {
            release(&mut pin);
            info!("CAN: frame heard; the log stops here (UART0 off {})", pins.tx_name);
        }
        // One time for the whole wake: the link takes a time earlier than its
        // last heartbeat for a lost hub.
        let now = Instant::now();
        let now_ms = now.as_millis();

        let mut bus_off = false;
        match received {
            Ok(Ok(frame)) => {
                // The link sees every frame first.
                let id = match frame.identifier() {
                    twai::Id::Standard(id) if !frame.is_remote_request() => Some(id.as_raw()),
                    _ => None,
                };
                match link.receive(id, frame.data(), now_ms) {
                    Event::CarFramesSeen => report_car_frame(&frame),
                    event => report(event),
                }
                if let Some(id) = id {
                    for signal in &mut car {
                        signal.receive(id, frame.data(), now);
                    }
                    if link.hub_present() {
                        for signal in &mut hub {
                            signal.receive(id, frame.data(), now);
                        }
                    }
                }
            }
            // Bus-off, reported by the driver or found once the deadline
            // passed. A report this controller doesn't bear out is stale: the
            // driver's receive queue outlives a dropped controller.
            Ok(Err(twai::EspTwaiError::BusOff)) | Err(_) if can.is_bus_off() => bus_off = true,
            // A garbled or overrun frame, a stale bus-off, or the deadline passed.
            Ok(Err(_)) | Err(_) => {}
        }
        report(link.tick(now_ms));
        // The hub can go with `HubLost` or, at a first heartbeat of another
        // protocol version, with `WrongVersion`.
        if !link.hub_present() {
            for signal in hub.iter_mut().filter(|s| s.live()) {
                signal.clear();
            }
        }
        for signal in car.iter_mut().chain(&mut hub) {
            signal.expire(now);
        }

        if bus_off && normal {
            // Only a transmitter's errors count towards bus-off, so in normal
            // mode it means this display's requests are failing.
            link.transmit_failed();
            warn!("CAN: transmit failed; is the transceiver's D wired to {}?", pins.tx_name);
        }

        // Settle the mode for this wake, then send the request if one is due.
        // A send is awaited before anything else, so a rebuild never drops a
        // frame in flight.
        let shown = MIXTURE_SHOWN.load(Ordering::Relaxed);
        loop {
            let transmit = !bus_off && link.transmitting(shown, now_ms) && has_tx;
            if transmit != normal {
                // The old controller goes first: the new one needs TWAI0.
                if normal {
                    // Stopped first, so its transmit output is recessive when
                    // its clock stops; then the pin comes off it.
                    drop(can.stop());
                    if let Some(tx) = &mut pins.tx {
                        release(tx);
                    }
                    info!("CAN: listen-only");
                } else {
                    drop(can);
                    info!("CAN: requesting the mixture (normal mode)");
                }
                let tx = if transmit { pins.tx.as_mut().map(|tx| tx.reborrow()) } else { None };
                can = start(pins.twai.reborrow(), pins.rx.reborrow(), tx);
                normal = transmit;
            }
            if !(normal && link.request_due(now_ms)) {
                break;
            }
            match with_timeout(SEND_TIMEOUT, can.transmit_async(&request)).await {
                Ok(Ok(())) => break,
                // Aborted (no acknowledgment), bus-off, or not out within
                // SEND_TIMEOUT. The link now says to stop, so the next pass
                // goes back to listen-only, which also drops a frame still
                // waiting to go.
                Ok(Err(_)) | Err(_) => {
                    link.transmit_failed();
                    warn!("CAN: transmit failed; is the transceiver's D wired to {}?", pins.tx_name);
                }
            }
        }

        if bus_off {
            recover_from_bus_off(&mut can, car.iter_mut().chain(&mut hub)).await;
        }
    }
}

/// Logs what the link reports, except the car lock ([`report_car_frame`]).
fn report(event: Event) {
    match event {
        Event::None | Event::CarFramesSeen => {}
        Event::HubFound => info!("CAN: hub found (protocol {})", link::VERSION),
        Event::HubLost => warn!("CAN: hub lost"),
        Event::WrongVersion(version) => warn!("CAN: hub speaks protocol {version}, expected {}", link::VERSION),
    }
}

/// Logs the car lock, with the frame that set it.
fn report_car_frame(frame: &EspTwaiFrame) {
    let remote = if frame.is_remote_request() { ", remote" } else { "" };
    match frame.identifier() {
        twai::Id::Standard(id) => warn!("CAN: car frames seen (0x{:03x}{remote}); not transmitting", id.as_raw()),
        twai::Id::Extended(id) => warn!("CAN: car frames seen (0x{:08x}, extended); not transmitting", id.as_raw()),
    }
}

/// Clears the readings, starts bus-off recovery once and waits for it to
/// finish, yielding to the other tasks meanwhile. `receive_async` fails
/// immediately for as long as it lasts. Only a transmitter goes bus-off, and
/// a controller found bus-off in normal mode has already been rebuilt
/// listen-only, a fresh start, so this rarely waits.
async fn recover_from_bus_off<'s>(twai: &mut Twai<'_, Async>, signals: impl Iterator<Item = &'s mut Signal>) {
    warn!("CAN bus-off; recovering");
    for signal in signals {
        signal.clear();
    }
    twai.initiate_recovery();
    while twai.is_bus_off() {
        Timer::after(BUS_OFF_POLL).await;
    }
    info!("CAN bus-off recovery complete");
}
