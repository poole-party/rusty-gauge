//! The car side: TWAI0 on the car's own bus, through a transceiver whose Rs
//! the hub drives.
//!
//! The controller runs listen-only, its transmit output on no pin. It hears the
//! gauges' frames and the OBD-II reply ([`hub::CAR_FILTER_GROUPS`]):
//! - the RPM frame, with a valid value, tells the poller the engine computer is
//!   awake.
//! - a reply on [`obd::REPLY_ID`] goes to the poller: the mixture, or another
//!   tester's traffic.
//! - a frame in [`link::FORWARDED_IDS`] is queued for the display bus as it
//!   came (ID, length and data). Nothing else is forwarded.
//!
//! Only standard data frames are used: an 11-bit filter can also pass an
//! extended frame.
//!
//! This is the only code that transmits on the car's bus, and only while
//! [`hub::Poller`] says `Polling`. Then Rs goes low first, and 1 ms later TWAI0
//! is rebuilt in normal mode on GPIO21. A request ([`obd::MIXTURE_REQUEST`] to
//! [`obd::REQUEST_ID`], never 0x7DF) goes out whenever the poller says one is
//! due, and is awaited, for up to 50 ms, before anything else happens. A
//! request that is aborted (no acknowledgment), ends in bus-off or isn't out
//! within 50 ms is a transmit failure: polling stops until the gauge leaves the
//! screen and comes back. Once polling stops, TWAI0 is rebuilt listen-only and
//! GPIO21 made a plain input first, then Rs goes high.
//!
//! Outside polling two locks keep the hub off the car's bus: the controller is
//! listen-only with no transmit pin, and the transceiver is in standby.
//!
//! A panic halts the hub (esp-backtrace doesn't reset it), and a controller left
//! in normal mode would go on acknowledging frames and sending error frames on
//! the car's bus. So the panic handler first calls [`custom_pre_backtrace`],
//! which releases Rs with one register write: the transceiver goes to standby,
//! and nothing the halted controller does reaches the bus. The watchdog then
//! restarts the hub.
//!
//! A hang without a panic would leave Rs low and TWAI0 in normal mode too. So
//! this task runs TIMG1's watchdog (MWDT1), enabled before its loop with a
//! [`WATCHDOG_TIMEOUT`] of 1 s and fed only here: once per pass of the loop,
//! which wakes at least every 10 ms even on a silent bus, and on each bus-off
//! poll. A request in flight (up to 51 ms with Rs's settling) and a first
//! bus-off poll (50 ms) stretch the gap between feeds to about 110 ms at most.
//! A task that runs without yielding, a starved executor or a car task stuck
//! anywhere stops the feed. After 1 s the watchdog resets everything outside
//! the LP system (a core reset): the CPU, TWAI0, the GPIO matrix and the IO
//! MUX. GPIO3 is an LP pad, but it is the IO MUX's, not the LP IO MUX's
//! (esp-hal hands it back and releases any pad hold when `Output::new` takes
//! it), so its output goes off with the rest, the pull-up puts Rs high, and
//! the hub boots again (`hub: restarted by the watchdog`). The RTC watchdog,
//! whose system reset would take the LP system too, isn't used: a USB-JTAG
//! reset (flashing) is only a core reset, which leaves it running, and
//! espflash doesn't turn it off on the C6.
//!
//! Wiring:
//! - GPIO22: transceiver R (RXD).
//! - GPIO21: transceiver D (TXD), with a 4.7 kΩ pull-up to 3V3. The pin is an
//!   input except in normal mode, so the pull-up holds D recessive at power-up,
//!   through boot and while listening.
//! - GPIO3: transceiver Rs (a wire added to the module), with a 1 kΩ pull-up to
//!   3V3 against the module's 10 kΩ to ground. An open-drain output: released,
//!   Rs sits near 3.0 V, above the 0.75 × VCC standby threshold, so the
//!   transceiver's driver is off through power-up, boot, any reset and a panic.
//!   Driven low, the transceiver can drive the bus. The receiver works either
//!   way.

use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::{
    Async,
    gpio::{DriveMode, Flex, Input, InputConfig, Level, NoPin, Output, OutputConfig, Pin, Pull},
    peripherals::{GPIO, GPIO3, GPIO21, GPIO22, TIMG1, TWAI0},
    timer::timg::{MwdtStage, Wdt},
    twai::{self, BaudRate, EspTwaiError, EspTwaiFrame, StandardId, Twai, TwaiConfiguration, TwaiMode, filter::DualStandardFilter},
};
use gauge_core::{
    can,
    hub::{self, PollState},
    link, obd,
};
use log::{info, warn};

use crate::shared::{self, Forward};

const _: () = assert!(can::BITRATE == 500_000, "BaudRate below must match can::BITRATE");

/// The longest the task sleeps between looks at the poller, which wants one at
/// least every 10 ms.
const TICK: Duration = Duration::from_millis(10);
/// How long a request may take to go out before it counts as failed.
const SEND_TIMEOUT: Duration = Duration::from_millis(50);
/// How often to check whether bus-off recovery has finished.
const BUS_OFF_POLL: Duration = Duration::from_millis(50);
/// The wait between driving Rs low and building the normal-mode controller,
/// for the transceiver to leave standby. The design gives no wake time, so
/// this is margin.
const RS_SETTLE: Duration = Duration::from_millis(1);
/// Rs's GPIO number, for [`custom_pre_backtrace`]. [`car_task`] checks it
/// against the pin it's given.
const RS_GPIO: u8 = 3;
/// How long the car task may go without feeding the watchdog before it resets
/// the hub.
const WATCHDOG_TIMEOUT: esp_hal::time::Duration = esp_hal::time::Duration::from_millis(1_000);
const _: () = assert!(
    4 * (TICK.as_millis() + RS_SETTLE.as_millis() + SEND_TIMEOUT.as_millis() + BUS_OFF_POLL.as_millis()) < WATCHDOG_TIMEOUT.as_millis(),
    "the car task's longest wait between feeds must stay well under the watchdog's timeout"
);

/// Releases Rs to its pull-up on a panic, which puts the transceiver in
/// standby: esp-backtrace's panic handler calls this first (its
/// `custom-pre-backtrace` feature), then prints and halts. Once [`car_task`]
/// has started the watchdog, that restarts the hub within 1 s. A controller
/// halted in normal mode would otherwise go on acknowledging frames and sending
/// error frames on the car's bus until then.
///
/// One register write, needing no driver state: GPIO3's output enable cleared,
/// which lets go of the open-drain output whatever it was driving. TWAI0 isn't
/// touched.
#[unsafe(no_mangle)]
fn custom_pre_backtrace() {
    // SAFETY: a write-1-to-clear register: only GPIO3's output enable changes.
    GPIO::regs().enable_w1tc().write(|w| unsafe { w.bits(1 << RS_GPIO) });
}

/// Starts the controller on reborrowed pins: in normal mode on `tx`, or
/// listen-only with its transmit output on no pin. Either way it passes
/// [`hub::CAR_FILTER_GROUPS`], data frames only. The masks also pass other IDs
/// that differ from a group only where the group differs (128 per group);
/// [`receive`] ignores them.
fn start<'a>(twai: TWAI0<'a>, rx: GPIO22<'a>, tx: Option<GPIO21<'a>>) -> Twai<'a, Async> {
    let config = match tx {
        Some(tx) => TwaiConfiguration::new(twai, rx, tx, BaudRate::B500K, TwaiMode::Normal),
        // `new_no_transceiver` only differs from `new` in the pin setup: it puts a
        // pull-up on RX and makes TX open-drain, which doesn't matter with no TX pin.
        None => TwaiConfiguration::new_no_transceiver(twai, rx, NoPin, BaudRate::B500K, TwaiMode::ListenOnly),
    };
    let mut config = config.into_async();
    let id = |raw| StandardId::new(raw).expect("11-bit id");
    let [g1, g2] = hub::CAR_FILTER_GROUPS;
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

/// Takes GPIO21 off the controller: a plain input with its output off, so the
/// 4.7 kΩ pull-up holds D recessive. The chip's own pull-up goes on too, a
/// second one that still holds D recessive if the resistor is missing.
/// esp-hal's TWAI driver never lets go of the pin, not even when dropped, so
/// this follows every normal-mode controller.
///
/// It also sets the pin's output latch high (recessive): starting a normal-mode
/// controller turns the pin's output on just before connecting the controller
/// to it, and in between the pin drives that latch, which starts low.
fn release(tx: &mut GPIO21<'_>) {
    // `Flex::new` turns the output off before anything else.
    Flex::new(tx.reborrow()).set_high();
    let _ = Input::new(tx.reborrow(), InputConfig::default().with_pull(Pull::Up));
}

/// Listens to the car's bus, forwards the gauges' frames, and polls the
/// mixture while the poller allows it (see the module doc).
#[embassy_executor::task]
pub async fn car_task(mut twai: TWAI0<'static>, mut rx: GPIO22<'static>, mut tx: GPIO21<'static>, rs: GPIO3<'static>, mut watchdog: Wdt<TIMG1<'static>>) -> ! {
    // The panic hook releases Rs by its number.
    assert_eq!(rs.number(), RS_GPIO, "RS_GPIO must name the Rs pin");
    // Before TWAI0 is touched: Rs released to its pull-up (standby), and D
    // recessive whatever the pin was doing.
    let mut rs = Output::new(rs, Level::High, OutputConfig::default().with_drive_mode(DriveMode::OpenDrain));
    release(&mut tx);
    // From here on, a car task that stops waking restarts the hub (see the
    // module doc). Its timeout first, then `enable`'s fixed actions: stage 0
    // resets the core ("reset system" in esp-hal), the other stages are off.
    watchdog.set_timeout(MwdtStage::Stage0, WATCHDOG_TIMEOUT);
    watchdog.enable();
    watchdog.feed();

    let request = EspTwaiFrame::new(StandardId::new(obd::REQUEST_ID).expect("11-bit id"), &obd::MIXTURE_REQUEST).expect("8 bytes");
    let mut bus = start(twai.reborrow(), rx.reborrow(), None);
    // Whether `bus` is in normal mode, with Rs low.
    let mut normal = false;
    // The poller's state as last logged.
    let mut logged = PollState::Idle;

    loop {
        let received = with_timeout(TICK, bus.receive_async()).await;
        // Once per pass, here and nowhere else in the hub.
        watchdog.feed();
        // One time for every poller call in this wake.
        let now = Instant::now().as_millis();

        let mut bus_off = false;
        match received {
            Ok(Ok(frame)) => receive(&frame, now),
            // Bus-off, reported by the driver or found once the wait timed out.
            // A report this controller doesn't bear out is stale: the driver's
            // receive queue outlives a dropped controller.
            Ok(Err(EspTwaiError::BusOff)) | Err(_) if bus.is_bus_off() => bus_off = true,
            // A garbled or overrun frame, a stale bus-off, or the wait timed out.
            Ok(Err(_)) | Err(_) => {}
        }

        if bus_off && normal {
            // Only a transmitter's errors count towards bus-off, so in normal
            // mode it means the requests are failing.
            transmit_failed("bus-off");
        }

        // Settle the mode for this wake, then send the request if one is due.
        // A send is awaited before anything else, so a rebuild never cuts one
        // short.
        loop {
            let state = shared::with(|s| s.poller.state(now));
            if state != logged {
                report(state);
                logged = state;
            }
            // A bus-off controller is rebuilt listen-only before it recovers.
            let polling = !bus_off && state == PollState::Polling;
            if polling != normal {
                if polling {
                    // Rs low first, then the controller that can drive D. The
                    // listen-only one goes on receiving through the wait.
                    rs.set_low();
                    Timer::after(RS_SETTLE).await;
                    drop(bus);
                    bus = start(twai.reborrow(), rx.reborrow(), Some(tx.reborrow()));
                } else {
                    // Stopped first, so its transmit output is recessive when its
                    // clock stops; then the pin comes off it. Rs goes high only
                    // once the controller is listen-only.
                    drop(bus.stop());
                    release(&mut tx);
                    bus = start(twai.reborrow(), rx.reborrow(), None);
                    rs.set_high();
                }
                normal = polling;
            }
            if !(normal && shared::with(|s| s.poller.request_due(now))) {
                break;
            }
            // The poller stops polling after a failure, so the next pass goes
            // back to listen-only.
            let reason = match with_timeout(SEND_TIMEOUT, bus.transmit_async(&request)).await {
                Ok(Ok(())) => {
                    shared::with(|s| s.stats.requests_sent += 1);
                    break;
                }
                Ok(Err(EspTwaiError::TransmissionAborted)) => "aborted, no acknowledgment",
                Ok(Err(EspTwaiError::BusOff)) => "bus-off",
                Ok(Err(_)) => "transmit error",
                Err(_) => "not sent within 50 ms",
            };
            transmit_failed(reason);
        }

        if bus_off {
            recover_from_bus_off(&mut bus, &mut watchdog).await;
        }
    }
}

/// Uses a frame from the car (see the module doc).
fn receive(frame: &EspTwaiFrame, now: u64) {
    let twai::Id::Standard(id) = frame.identifier() else { return };
    if frame.is_remote_request() {
        return;
    }
    let (id, data) = (id.as_raw(), frame.data());
    if can::decode_rpm(id, data).is_some() {
        shared::with(|s| s.poller.rpm_seen(now));
    }
    if id == obd::REPLY_ID {
        shared::with(|s| match s.poller.reply(data, now) {
            obd::Reply::Mixture { .. } => s.stats.mixture_replies += 1,
            obd::Reply::Other => s.stats.tester_replies += 1,
        });
    }
    if link::FORWARDED_IDS.contains(&id) {
        let mut padded = [0; 8];
        padded[..data.len()].copy_from_slice(data);
        shared::forward(Forward { id, len: data.len() as u8, data: padded });
    }
}

/// Tells the poller a request failed, which stops polling until the gauge
/// leaves the screen and comes back.
fn transmit_failed(reason: &str) {
    shared::with(|s| {
        s.poller.transmit_failed();
        s.stats.transmit_failures += 1;
    });
    warn!("hub: mixture request failed ({reason}); is the car transceiver's D wired to GPIO21 and Rs to GPIO3?");
}

/// Logs a change of the poller's state.
fn report(state: PollState) {
    match state {
        PollState::Polling => info!("hub: polling the mixture"),
        PollState::Idle => info!("hub: not polling (no request)"),
        PollState::Blocked(why) => info!("hub: not polling ({why:?})"),
    }
}

/// Starts bus-off recovery once and waits for it to finish, yielding to the
/// other tasks meanwhile and feeding the watchdog at each look. `receive_async`
/// fails immediately for as long as it lasts. Only a transmitter goes bus-off,
/// and a controller found bus-off in normal mode has already been rebuilt
/// listen-only, a fresh start, so this rarely waits, and never runs in normal
/// mode.
async fn recover_from_bus_off(bus: &mut Twai<'_, Async>, watchdog: &mut Wdt<TIMG1<'static>>) {
    warn!("hub: car CAN bus-off; recovering");
    bus.initiate_recovery();
    while bus.is_bus_off() {
        Timer::after(BUS_OFF_POLL).await;
        watchdog.feed();
    }
    info!("hub: car CAN bus-off recovery complete");
}
