//! The display side: TWAI1 on the display bus, the hub's own bus to the
//! displays ([`link`]).
//!
//! It transmits nothing until it has shown it isn't wired to the car's bus
//! ([`hub::DisplayPort`]). TWAI1 starts listen-only, its transmit output on no
//! pin, and waits for the car port to hear the RPM frame, then listens 1 s more
//! while the RPM stays live. Its filter passes the displays' request
//! ([`link::REQUEST_ID`]) and the car's RPM frame, data frames only. A frame
//! heard here on any other ID (or an extended or remote frame), then or later,
//! means the port is on the car's bus: it logs `hub: display port sees the
//! car's frames; check the wiring`, goes back to listen-only if it was sending,
//! and never transmits again until power-off.
//!
//! After that second TWAI1 is rebuilt in self-test mode on GPIO16, which sends
//! without needing an acknowledgment (so the hub runs the same with no display
//! listening), and sends:
//! - the heartbeat ([`link::HEARTBEAT_ID`]) every 100 ms: a rolling counter, and
//!   whether the car's RPM is live and the mixture is being polled.
//! - the engine frame ([`link::ENGINE_ID`]) every 50 ms: the oil temperature
//!   and the mixture.
//! - each car frame the car side forwards, as it comes.
//!
//! Every frame goes out with a plain transmission request, never
//! self-reception: this port must never hear the RPM frame it forwards, which
//! would refuse it.
//!
//! A send that fails or isn't out within 10 ms is counted, and logged once
//! until a send goes out again; sending goes on (this bus is the hub's own).
//! While sends fail, forwarded frames wait in the queue (the car side drops the
//! oldest) and only the heartbeat and engine frame try the bus. A bus-off is
//! recovered in place. Nothing here waits on the car side.
//!
//! A mixture request ([`link::REQUEST`] on [`link::REQUEST_ID`]) heard once the
//! port is up goes to the poller. Before that, or once it's refused, no reading
//! could reach a display.
//!
//! Wiring (an unmodified transceiver module, keeping its 120 Ω: the display bus
//! is terminated here and at its far end):
//! - GPIO17: transceiver R (RXD).
//! - GPIO16: transceiver D (TXD), through the board's 499 Ω. It is UART0's TX
//!   from the boot ROM, so the boot text reaches only the display bus. The task
//!   takes it off UART0 first thing, and it stays an input with the chip's
//!   pull-up except in self-test mode (this side has no pull-up resistor).
//! - Rs stays on the module's 10 kΩ to ground (slope control).

use core::future::pending;

use embassy_futures::select::{Either3, select3};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::{
    Async,
    gpio::AnyPin,
    peripherals::{GPIO16, GPIO17, TWAI1},
    twai::{self, EspTwaiError, EspTwaiFrame, StandardId, Twai, TwaiMode},
};
use gauge_core::{
    hub::{self, DisplayPort, PollState, PortState},
    link::{self, EngineFrame, Heartbeat},
};
use log::{info, warn};

use crate::{
    controller::{release, start},
    shared::{self, FORWARD},
};

/// The longest the task sleeps between looks at the port.
const TICK: Duration = Duration::from_millis(10);
/// How long a send may take to go out before it counts as failed.
const SEND_TIMEOUT: Duration = Duration::from_millis(10);
/// How often to check whether bus-off recovery has finished.
const BUS_OFF_POLL: Duration = Duration::from_millis(50);

/// Checks that the display port isn't on the car's bus, then feeds the
/// displays (see the module doc).
#[embassy_executor::task]
pub async fn display_task(mut twai: TWAI1<'static>, rx: GPIO17<'static>, tx: GPIO16<'static>) -> ! {
    let (mut rx, mut tx): (AnyPin, AnyPin) = (rx.into(), tx.into());
    // GPIO16 is UART0's TX from the boot ROM: off it before TWAI1 is touched.
    release(&mut tx);

    let id = |raw| StandardId::new(raw).expect("11-bit id");
    let (heartbeat_id, engine_id) = (id(link::HEARTBEAT_ID), id(link::ENGINE_ID));
    let mut bus = start(twai.reborrow(), rx.reborrow(), None, hub::DISPLAY_FILTER_GROUPS);
    let mut port = DisplayPort::new();
    // The port's state as of the last wake.
    let mut state = PortState::WaitingForCar;
    // Whether `bus` is in self-test mode, on GPIO16.
    let mut sending = false;
    // Whether the last send failed: logged once, until one goes out again.
    let mut failing = false;
    let mut counter = 0u8;
    // When the next heartbeat and engine frame are due, once sending.
    let (mut next_heartbeat, mut next_engine) = (0, 0);

    loop {
        let mut deadline = Instant::now() + TICK;
        if sending {
            deadline = deadline.min(Instant::from_millis(next_heartbeat.min(next_engine)));
        }
        // While sends fail, forwarded frames wait for the heartbeat or the
        // engine frame to get through.
        let take_forward = sending && !failing;
        let forward = async move { if take_forward { FORWARD.receive().await } else { pending().await } };
        // A frame already heard wins, so it's checked before this wake sends.
        let woke = select3(bus.receive_async(), forward, Timer::at(deadline)).await;
        // One time for the whole wake: the port, the poller and the sends.
        let now = Instant::now().as_millis();

        let mut forwarded = None;
        match woke {
            Either3::First(Ok(frame)) => receive(&mut port, &frame, state == PortState::Transmitting, now),
            Either3::Second(frame) => forwarded = Some(frame),
            // A garbled or overrun frame, a bus-off (checked below), or the deadline.
            Either3::First(Err(_)) | Either3::Third(()) => {}
        }

        let ticked = shared::with(|s| {
            let state = port.tick(s.poller.rpm_live(now), now);
            s.port = state;
            state
        });
        if ticked != state {
            report(ticked);
            state = ticked;
        }

        // Up once the port is `Transmitting`; back to listen-only only when it's
        // refused, which is for good.
        let up = state == PortState::Transmitting;
        if up != sending {
            if up {
                drop(bus);
                bus = start(twai.reborrow(), rx.reborrow(), Some((tx.reborrow(), TwaiMode::SelfTest)), hub::DISPLAY_FILTER_GROUPS);
                info!("hub: display bus up");
                (next_heartbeat, next_engine) = (now, now);
            } else {
                // Stopped first, so its transmit output is recessive when its
                // clock stops; then the pin comes off it.
                drop(bus.stop());
                release(&mut tx);
                bus = start(twai.reborrow(), rx.reborrow(), None, hub::DISPLAY_FILTER_GROUPS);
            }
            sending = up;
        }

        let mut failure = None;
        let mut sent = false;
        if !sending {
            // Nothing goes out, so the car's frames aren't kept.
            while FORWARD.try_receive().is_ok() {}
        } else if !bus.is_bus_off() {
            let heartbeat = due(&mut next_heartbeat, link::HEARTBEAT_PERIOD_MS, now).then(|| {
                let status = shared::with(|s| {
                    let rpm = if s.poller.rpm_live(now) { link::STATUS_RPM_LIVE } else { 0 };
                    let polling = if s.poller.state(now) == PollState::Polling { link::STATUS_POLLING } else { 0 };
                    rpm | polling
                });
                let data = Heartbeat { counter, status }.encode();
                counter = counter.wrapping_add(1);
                EspTwaiFrame::new(heartbeat_id, &data).expect("8 bytes")
            });
            let engine = due(&mut next_engine, link::ENGINE_PERIOD_MS, now).then(|| {
                let readings = shared::with(|s| EngineFrame { oil_temp_f: s.oil_temp_f, afr: s.poller.afr(now) });
                EspTwaiFrame::new(engine_id, &readings.encode()).expect("8 bytes")
            });
            // Each send is awaited before the next. The first to fail ends this
            // wake's sending.
            for (frame, is_forward) in [(heartbeat, false), (engine, false), (forwarded, true)] {
                let Some(frame) = frame else { continue };
                match send(&mut bus, &frame).await {
                    Ok(()) => {
                        sent = true;
                        if is_forward {
                            shared::with(|s| s.stats.display_sent += 1);
                        }
                    }
                    Err(why) => {
                        failure = Some(why);
                        break;
                    }
                }
            }
        }

        if bus.is_bus_off() {
            failure = failure.or(Some("bus-off"));
            recover_from_bus_off(&mut bus).await;
        }
        match failure {
            Some(why) => {
                shared::with(|s| s.stats.display_failures += 1);
                if !failing {
                    warn!("hub: display bus send failed ({why}); is the display transceiver's D wired to GPIO16 and R to GPIO17?");
                    failing = true;
                }
            }
            None if sent && failing => {
                info!("hub: display bus sends going out again");
                failing = false;
            }
            None => {}
        }
    }
}

/// Uses a frame heard on the display port: every one goes to the port, which
/// refuses it for any but a request, and a request heard while the port is
/// `up` goes to the poller.
fn receive(port: &mut DisplayPort, frame: &EspTwaiFrame, up: bool, now: u64) {
    let id = match frame.identifier() {
        twai::Id::Standard(id) if !frame.is_remote_request() => Some(id.as_raw()),
        _ => None,
    };
    if port.frame(id) {
        report_refusal(frame);
    }
    if up && id == Some(link::REQUEST_ID) && *frame.data() == link::REQUEST {
        shared::with(|s| s.poller.request_seen(now));
    }
}

/// Whether a frame sent every `period_ms` is due at `now`. If it is, `next`
/// moves on by a period, or to a period from now if the task fell a whole
/// period behind.
fn due(next: &mut u64, period_ms: u64, now: u64) -> bool {
    if now < *next {
        return false;
    }
    *next = if *next + period_ms > now { *next + period_ms } else { now + period_ms };
    true
}

/// Sends `frame` and waits until it's out, for up to [`SEND_TIMEOUT`].
async fn send(bus: &mut Twai<'_, Async>, frame: &EspTwaiFrame) -> Result<(), &'static str> {
    match with_timeout(SEND_TIMEOUT, bus.transmit_async(frame)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(EspTwaiError::TransmissionAborted)) => Err("aborted after bus errors"),
        Ok(Err(EspTwaiError::BusOff)) => Err("bus-off"),
        Ok(Err(_)) => Err("transmit error"),
        Err(_) => Err("not sent within 10 ms"),
    }
}

/// Logs the port's progress towards sending. Its coming up and its refusal are
/// logged where they happen.
fn report(state: PortState) {
    match state {
        PortState::WaitingForCar => info!("hub: display port waiting for the car's RPM frame"),
        PortState::Listening { .. } => info!("hub: car heard; display port listening for {} ms", hub::LISTEN_FIRST_MS),
        PortState::Transmitting | PortState::Refused => {}
    }
}

/// Logs the refusal, with the frame that caused it.
fn report_refusal(frame: &EspTwaiFrame) {
    let remote = if frame.is_remote_request() { ", remote" } else { "" };
    match frame.identifier() {
        twai::Id::Standard(id) => warn!("hub: display port sees the car's frames; check the wiring (heard 0x{:03x}{remote})", id.as_raw()),
        twai::Id::Extended(id) => warn!("hub: display port sees the car's frames; check the wiring (heard 0x{:08x}, extended{remote})", id.as_raw()),
    }
}

/// Starts bus-off recovery and waits for it to finish, yielding to the other
/// tasks meanwhile. Only a transmitter goes bus-off, so this is the self-test
/// controller: it rejoins once the bus has been idle long enough, still in
/// self-test mode, and the sends go on.
async fn recover_from_bus_off(bus: &mut Twai<'_, Async>) {
    bus.initiate_recovery();
    while bus.is_bus_off() {
        Timer::after(BUS_OFF_POLL).await;
    }
}
