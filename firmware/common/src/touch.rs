//! Touch input: follows the controller from its interrupt line and turns its
//! samples into gestures for the UI loop.

use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::gpio::Input;
use gauge_core::touch::{Gesture, GestureDetector};

/// Touch gestures, in panel coordinates, for the UI loop. A drag reports a
/// move every sample (about 66 a second) and the UI loop drains this at its
/// frame rate, so it holds several frames' worth. When a slow frame lets it
/// fill up anyway, [`run`] folds moves together until there is room.
pub static GESTURES: Channel<CriticalSectionRawMutex, Gesture, 16> = Channel::new();

/// A touch controller the shared loop can follow.
#[allow(async_fn_in_trait, reason = "one cooperative executor; no Send futures needed")]
pub trait TouchController {
    type Error;
    /// The first touch point in panel coordinates, or `None` when nothing is
    /// touching. An error is a failed read: it says nothing about the finger.
    async fn read(&mut self) -> Result<Option<(i32, i32)>, Self::Error>;
}

/// Follows the controller from its interrupt line and sends gestures to
/// [`GESTURES`]. Each board runs it from its own task, since embassy tasks
/// can't be generic.
pub async fn run(mut touch: impl TouchController, mut int: Input<'static>) -> ! {
    let mut gestures = GestureDetector::new();
    // Drag distance not yet sent because the queue was full.
    let mut unsent_dy = 0;
    loop {
        // Wait for the controller to flag a touch. The timeout is a safety
        // net in case an edge is missed.
        let _ = with_timeout(Duration::from_secs(1), int.wait_for_falling_edge()).await;

        // Follow the touch until the finger lifts. A failed read isn't a
        // lift: mid-drag, that would turn the rest of the drag into a fresh
        // press that could end as a tap.
        loop {
            let sample = touch.read().await;
            let now = Instant::now().as_millis();
            let gesture = match sample {
                Ok(touch) => gestures.update(now, touch),
                Err(_) => gestures.read_failed(now),
            };
            if let Some(g) = gesture {
                log::debug!("{g:?}");
            }
            // Moves are sent when there is room, added together if they had
            // to wait, so the list still ends up where the finger took it.
            if let Some(Gesture::Drag { dy }) = gesture {
                unsent_dy += dy;
            }
            if unsent_dy != 0 && GESTURES.try_send(Gesture::Drag { dy: unsent_dy }).is_ok() {
                unsent_dy = 0;
            }
            // Everything else must arrive, after any moves still owed, so
            // wait for room rather than drop it.
            if let Some(g) = gesture
                && !matches!(g, Gesture::Drag { .. })
            {
                if unsent_dy != 0 {
                    GESTURES.send(Gesture::Drag { dy: unsent_dy }).await;
                    unsent_dy = 0;
                }
                GESTURES.send(g).await;
            }
            if !gestures.pressed() {
                break;
            }
            Timer::after_millis(15).await;
        }
    }
}
