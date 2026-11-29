//! Engine RPM from the car's CAN bus, through the ESP32-S3's built-in CAN
//! controller (TWAI) and an external 3.3 V CAN transceiver.
//!
//! The controller runs in listen-only mode: it never transmits, not even the
//! acknowledge bit, so it can't disturb the car's bus. The other nodes on the
//! bus acknowledge every frame anyway. Its transmit output isn't connected to
//! any pin; tie the transceiver's TXD to 3V3 so it stays recessive.
//!
//! Wiring (12-pin header):
//! - GPIO44 (marked RXD): transceiver RXD. GPIO44 is the UART0 receive pin, an
//!   input at boot, so the boot ROM never drives it.
//! - 3V3 / GND: transceiver supply.
//! - transceiver CAN-H / CAN-L: OBD-II pins 6 / 14. No termination resistor; the
//!   car's bus is already terminated.
//!
//! The decoding is in [`gauge_core::can`].

use embassy_time::{Duration, Instant, Timer, with_deadline};
use esp_hal::{
    Async,
    gpio::{InputPin, NoPin},
    peripherals::TWAI0,
    twai::{self, BaudRate, StandardId, TwaiConfiguration, TwaiMode, filter::SingleStandardFilter},
};
use gauge_core::{can, sensor::Ema};
use log::{info, warn};

use crate::sensors;

const _: () = assert!(can::BITRATE == 500_000, "BaudRate below must match can::BITRATE");

/// RPM smoothing. The frames arrive every few milliseconds, so this only takes
/// the edge off the digit flicker; the bar still follows the engine closely.
const RPM_TAU_MS: f32 = 40.0;

/// Starts the CAN controller, listening only to the RPM frame.
pub fn start(twai0: TWAI0<'static>, rx: impl InputPin + 'static) -> twai::Twai<'static, Async> {
    // `new_no_transceiver` only differs from `new` in the pin setup: it puts a
    // pull-up on RX (so the bus reads idle, not noise, when nothing is plugged
    // in) and makes TX open-drain, which doesn't matter with no TX pin.
    let mut config = TwaiConfiguration::new_no_transceiver(twai0, rx, NoPin, BaudRate::B500K, TwaiMode::ListenOnly)
        .into_async();
    let id = StandardId::new(can::RPM_ID).expect("11-bit id");
    config.set_filter(SingleStandardFilter::new_from_code_mask(
        id,
        StandardId::MAX,
        false,
        true,
        [0, 0],
        [0, 0],
    ));
    config.start()
}

/// How often to check whether bus-off recovery has finished.
const BUS_OFF_POLL: Duration = Duration::from_millis(50);

#[embassy_executor::task]
pub async fn can_task(mut twai: twai::Twai<'static, Async>) {
    let mut ema = Ema::new(RPM_TAU_MS);
    let timeout = Duration::from_millis(can::RPM_TIMEOUT_MS);
    // When the last valid RPM arrived, while the reading is live.
    let mut last_valid: Option<Instant> = None;

    loop {
        // Wait until the reading would go stale. Frames that aren't a valid RPM
        // don't extend that, so a stream of them can't keep an old value up.
        let deadline = last_valid.map_or_else(|| Instant::now() + timeout, |t| t + timeout);
        let rpm = match with_deadline(deadline, twai.receive_async()).await {
            Ok(Ok(frame)) => match frame.identifier() {
                twai::Id::Standard(id) => can::decode_rpm(id.as_raw(), frame.data()),
                twai::Id::Extended(_) => None,
            },
            Ok(Err(twai::EspTwaiError::BusOff)) => {
                recover_from_bus_off(&mut twai).await;
                // Start over: the reading was cleared while recovering.
                last_valid = None;
                None
            }
            // A garbled or overrun frame, or the deadline passed.
            Ok(Err(_)) | Err(_) => None,
        };

        let now = Instant::now();
        let value = match (rpm, last_valid) {
            (Some(rpm), prev) => {
                if prev.is_none() {
                    info!("CAN: receiving RPM");
                }
                let dt = prev.map_or(0, |t| (now - t).as_millis());
                last_valid = Some(now);
                ema.update(Some(rpm), dt as f32)
            }
            // Still within the timeout: keep showing the last good value.
            (None, Some(t)) if now - t < timeout => continue,
            (None, prev) => {
                if prev.is_some() {
                    warn!("CAN: no valid RPM (0x{:03x}) for {} ms", can::RPM_ID, can::RPM_TIMEOUT_MS);
                }
                last_valid = None;
                ema.update(None, 0.0)
            }
        };
        sensors::update(|r| r.rpm = value);
    }
}

/// Starts bus-off recovery once and waits for it to finish, yielding to the
/// other tasks meanwhile. Listen-only mode never transmits, so this shouldn't
/// happen, but `receive_async` fails immediately for as long as it lasts.
async fn recover_from_bus_off(twai: &mut twai::Twai<'static, Async>) {
    warn!("CAN bus-off; recovering");
    sensors::update(|r| r.rpm = None);
    twai.initiate_recovery();
    while twai.is_bus_off() {
        Timer::after(BUS_OFF_POLL).await;
    }
    info!("CAN bus-off recovery complete");
}
