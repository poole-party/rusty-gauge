//! CST820 capacitive touch controller (I2C 0x15, interrupt on GPIO16, reset on
//! expander pin EXIO2). Register layout from Waveshare's driver: 0x02 holds
//! the number of touches, 0x03–0x06 the first touch's X and Y (12 bits each).

use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embedded_hal_async::i2c::I2c as _;
use esp_hal::gpio::Input;
use gauge_core::touch::{Gesture, GestureDetector};

use crate::board::{I2cError, SharedI2c};

/// Touch gestures, in panel coordinates, for the UI loop. A drag reports a
/// move every sample (about 66 a second) and the UI loop drains this at its
/// frame rate, so it holds several frames' worth. When a slow frame lets it
/// fill up anyway, [`touch_task`] folds moves together until there is room.
pub static GESTURES: Channel<CriticalSectionRawMutex, Gesture, 16> = Channel::new();

pub struct Cst820 {
    i2c: SharedI2c,
}

impl Cst820 {
    const ADDR: u8 = 0x15;
    const REG_TOUCH_COUNT: u8 = 0x02;

    pub fn new(i2c: SharedI2c) -> Self {
        Self { i2c }
    }

    /// The current touch point, or `None` when nothing is touching. The
    /// controller naps when idle and may not answer, which is an error.
    pub async fn read(&mut self) -> Result<Option<(i32, i32)>, I2cError> {
        let mut b = [0u8; 5];
        self.i2c.write_read(Self::ADDR, &[Self::REG_TOUCH_COUNT], &mut b).await?;
        if b[0] & 0x0F == 0 {
            return Ok(None);
        }
        let x = (((b[1] & 0x0F) as i32) << 8) | b[2] as i32;
        let y = (((b[3] & 0x0F) as i32) << 8) | b[4] as i32;
        Ok(Some((x, y)))
    }
}

#[embassy_executor::task]
pub async fn touch_task(mut touch: Cst820, mut int: Input<'static>) {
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
