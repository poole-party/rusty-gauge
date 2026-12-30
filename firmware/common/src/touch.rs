//! Touch input: follows the controller from its interrupt line and turns its
//! samples into gestures for the UI loop.

use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::gpio::Input;
use gauge_core::touch::{Gesture, GestureDetector, Move};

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
    // Moves of a drag not yet sent because the queue was full, as one.
    let mut unsent: Option<Move> = None;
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
            // Moves are sent when there is room, folded together if they had
            // to wait, so what the finger drags still ends up where it took it.
            if let Some(Gesture::Drag(m)) = gesture {
                unsent = Some(unsent.map_or(m, |u| u.then(m)));
            }
            if let Some(m) = unsent
                && GESTURES.try_send(Gesture::Drag(m)).is_ok()
            {
                unsent = None;
            }
            // Everything else must arrive, after any moves still owed, so
            // wait for room rather than drop it.
            if let Some(g) = gesture
                && !matches!(g, Gesture::Drag(_))
            {
                if let Some(m) = unsent.take() {
                    GESTURES.send(Gesture::Drag(m)).await;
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
