//! Starting a TWAI controller, sending on it and taking its transmit pin off it,
//! the same way on both of the hub's buses.

use embassy_time::{Duration, with_timeout};
use esp_hal::{
    Async,
    gpio::{AnyPin, Flex, Input, InputConfig, NoPin, Pull},
    twai::{BaudRate, EspTwaiError, EspTwaiFrame, Instance, StandardId, Twai, TwaiConfiguration, TwaiMode, filter::DualStandardFilter},
};
use gauge_core::can;

const _: () = assert!(can::BITRATE == 500_000, "BaudRate below must match can::BITRATE");

/// Starts the controller on reborrowed pins: on `tx` in its mode, or
/// listen-only with its transmit output on no pin. Either way it passes the
/// two filter `groups`, data frames only. A group's mask also passes other IDs
/// that differ from it only where its own IDs differ from each other; the
/// callers ignore or refuse them.
pub fn start<'a>(twai: impl Instance + 'a, rx: AnyPin<'a>, tx: Option<(AnyPin<'a>, TwaiMode)>, groups: [&[u16]; 2]) -> Twai<'a, Async> {
    let config = match tx {
        Some((tx, mode)) => TwaiConfiguration::new(twai, rx, tx, BaudRate::B500K, mode),
        // `new_no_transceiver` only differs from `new` in the pin setup: it puts a
        // pull-up on RX and makes TX open-drain, which doesn't matter with no TX pin.
        None => TwaiConfiguration::new_no_transceiver(twai, rx, NoPin, BaudRate::B500K, TwaiMode::ListenOnly),
    };
    let mut config = config.into_async();
    let id = |raw| StandardId::new(raw).expect("11-bit id");
    let [(code1, mask1), (code2, mask2)] = groups.map(can::group_filter);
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

/// Takes the transmit pin off whatever drives it (a controller, or UART0 from
/// the boot ROM on GPIO16): a plain input with its output off and the chip's
/// pull-up on, so D reads recessive. On the car side that's a second pull-up,
/// which still holds D recessive if the 4.7 kΩ resistor is missing. esp-hal's
/// TWAI driver never lets go of the pin, not even when dropped, so this follows
/// every controller that could transmit.
///
/// It also sets the pin's output latch high (recessive): starting a controller
/// turns the pin's output on just before connecting the controller to it, and
/// in between the pin drives that latch, which starts low.
pub fn release(tx: &mut AnyPin<'_>) {
    // `Flex::new` turns the output off before anything else.
    Flex::new(tx.reborrow()).set_high();
    let _ = Input::new(tx.reborrow(), InputConfig::default().with_pull(Pull::Up));
}

/// Sends `frame` and waits until it's out, for up to `timeout`. An error says
/// why it failed, for the log.
pub async fn send(bus: &mut Twai<'_, Async>, frame: &EspTwaiFrame, timeout: Duration) -> Result<(), &'static str> {
    match with_timeout(timeout, bus.transmit_async(frame)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(EspTwaiError::TransmissionAborted)) => Err("aborted after a bus error"),
        Ok(Err(EspTwaiError::BusOff)) => Err("bus-off"),
        Ok(Err(_)) => Err("transmit error"),
        Err(_) => Err("not sent in time"),
    }
}
