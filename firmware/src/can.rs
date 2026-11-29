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

use embassy_time::{Duration, with_timeout};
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

#[embassy_executor::task]
pub async fn can_task(mut twai: twai::Twai<'static, Async>) {
    let mut ema = Ema::new(RPM_TAU_MS);
    let mut last_ms = 0u64;
    let mut receiving = false;
    let timeout = Duration::from_millis(can::RPM_TIMEOUT_MS);

    loop {
        let rpm = match with_timeout(timeout, twai.receive_async()).await {
            Ok(Ok(frame)) => {
                let id = match frame.identifier() {
                    twai::Id::Standard(id) => id.as_raw(),
                    twai::Id::Extended(_) => continue,
                };
                let Some(rpm) = can::decode_rpm(id, frame.data()) else { continue };
                Some(rpm)
            }
            Ok(Err(twai::EspTwaiError::BusOff)) => {
                // Listen-only mode never transmits, so this shouldn't happen.
                warn!("CAN bus-off; recovering");
                twai.initiate_recovery();
                None
            }
            // A garbled or overrun frame: wait for the next one.
            Ok(Err(_)) => continue,
            Err(_) => None,
        };

        if rpm.is_some() != receiving {
            receiving = rpm.is_some();
            if receiving {
                info!("CAN: receiving RPM");
            } else {
                warn!("CAN: no RPM frame (0x{:03x}) for {} ms", can::RPM_ID, can::RPM_TIMEOUT_MS);
            }
        }

        let now = embassy_time::Instant::now().as_millis();
        let value = ema.update(rpm, now.saturating_sub(last_ms) as f32);
        last_ms = now;
        sensors::update(|r| r.rpm = value);
    }
}
