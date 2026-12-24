//! State more than one task reads or writes.
//!
//! [`with`] holds a critical section for the closure only: never await inside
//! it.

use core::cell::RefCell;

use critical_section::Mutex;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use esp_hal::twai::EspTwaiFrame;
use gauge_core::hub::{Poller, PortState};

/// Counts for the stats line.
#[derive(Clone, Copy, Default)]
pub struct Stats {
    /// Car frames put on the forward queue.
    pub forwarded: u32,
    /// Car frames dropped from the full queue, oldest first.
    pub dropped: u32,
    pub requests_sent: u32,
    pub mixture_replies: u32,
    /// Replies on 0x7E8 that aren't the mixture's.
    pub tester_replies: u32,
    pub transmit_failures: u32,
    /// Forwarded car frames sent on the display bus.
    pub display_sent: u32,
    /// Display-bus sends that failed or timed out (any frame).
    pub display_failures: u32,
}

pub struct Shared {
    pub poller: Poller,
    /// The display port's latest state, for [`forward`] and the stats line.
    pub port: PortState,
    pub oil_temp_f: Option<f32>,
    pub stats: Stats,
}

pub static SHARED: Mutex<RefCell<Shared>> = Mutex::new(RefCell::new(Shared {
    poller: Poller::new(),
    port: PortState::WaitingForCar,
    oil_temp_f: None,
    stats: Stats { forwarded: 0, dropped: 0, requests_sent: 0, mixture_replies: 0, tester_replies: 0, transmit_failures: 0, display_sent: 0, display_failures: 0 },
}));

pub fn with<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
    critical_section::with(|cs| f(&mut SHARED.borrow_ref_mut(cs)))
}

/// Car frames waiting for the display bus.
pub static FORWARD: Channel<CriticalSectionRawMutex, EspTwaiFrame, 32> = Channel::new();

/// Queues `frame` if the display port is up: until then nothing goes out. When
/// the queue is full the oldest frame goes instead, and `stats.dropped` counts
/// it.
pub fn forward(frame: EspTwaiFrame) {
    if with(|s| s.port) != PortState::Transmitting {
        return;
    }
    let full = FORWARD.try_send(frame).is_err();
    if full {
        // Only the car task sends, so the room this makes is still there.
        let _ = FORWARD.try_receive();
        let _ = FORWARD.try_send(frame);
    }
    with(|s| {
        s.stats.forwarded += 1;
        s.stats.dropped += full as u32;
    });
}
