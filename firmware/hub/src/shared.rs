//! State more than one task reads or writes.
//!
//! [`with`] holds a critical section for the closure only: never await inside
//! it.

use core::cell::RefCell;

use critical_section::Mutex;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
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
    /// The display port's latest state, for the stats line.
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

/// A car frame on its way to the display bus.
#[derive(Clone, Copy)]
pub struct Forward {
    pub id: u16,
    pub len: u8,
    pub data: [u8; 8],
}

/// Car frames waiting for the display bus.
pub static FORWARD: Channel<CriticalSectionRawMutex, Forward, 32> = Channel::new();

/// Queues `frame`. When the queue is full the oldest frame goes instead, and
/// `stats.dropped` counts it.
pub fn forward(frame: Forward) {
    if FORWARD.try_send(frame).is_err() {
        let dropped = FORWARD.try_receive().is_ok();
        // The room just made can only be taken by another sender, so a second
        // failure drops this frame instead.
        let sent = FORWARD.try_send(frame).is_ok();
        with(|s| {
            s.stats.dropped += dropped as u32 + !sent as u32;
            s.stats.forwarded += sent as u32;
        });
    } else {
        with(|s| s.stats.forwarded += 1);
    }
}
