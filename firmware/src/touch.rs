//! CST820 capacitive touch controller (I2C 0x15, interrupt on GPIO16, reset on
//! expander pin EXIO2). Register layout from Waveshare's driver: 0x02 holds
//! the number of touches, 0x03–0x06 the first touch's X and Y (12 bits each).

use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embedded_hal_async::i2c::I2c as _;
use esp_hal::gpio::Input;
use gauge_core::touch::TapDetector;

use crate::board::SharedI2c;

/// Taps, in panel coordinates, for the UI loop.
pub static TAPS: Channel<CriticalSectionRawMutex, (i32, i32), 4> = Channel::new();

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
    /// controller naps when idle and may not answer; that also reads as `None`.
    pub async fn read(&mut self) -> Option<(i32, i32)> {
        let mut b = [0u8; 5];
        self.i2c.write_read(Self::ADDR, &[Self::REG_TOUCH_COUNT], &mut b).await.ok()?;
        if b[0] & 0x0F == 0 {
            return None;
        }
        let x = (((b[1] & 0x0F) as i32) << 8) | b[2] as i32;
        let y = (((b[3] & 0x0F) as i32) << 8) | b[4] as i32;
        Some((x, y))
    }
}

#[embassy_executor::task]
pub async fn touch_task(mut touch: Cst820, mut int: Input<'static>) {
    let mut taps = TapDetector::new();
    loop {
        // Wait for the controller to flag a touch. The timeout is a safety
        // net in case an edge is missed.
        let _ = with_timeout(Duration::from_secs(1), int.wait_for_falling_edge()).await;

        // Follow the touch until the finger lifts.
        loop {
            let sample = touch.read().await;
            let now = Instant::now().as_millis();
            if let Some(tap) = taps.update(now, sample) {
                log::debug!("tap at {tap:?}");
                let _ = TAPS.try_send(tap);
            }
            if sample.is_none() {
                break;
            }
            Timer::after_millis(15).await;
        }
    }
}
