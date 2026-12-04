//! Touch on this board: a CST9217 on the shared I2C bus, reset on GPIO40,
//! interrupt on GPIO11.

use esp_hal::gpio::{Input, Output};
use gauge_core::{HEIGHT, WIDTH};
use gauge_firmware::{
    cst9217::{Cst9217, ReadError},
    i2c::SharedI2c,
    touch::{self, TouchController},
};
use log::{info, warn};

/// The CST9217 as fitted to this board: its axes run opposite to the panel's
/// (Waveshare's BSP mirrors both).
struct Mirrored(Cst9217);

impl TouchController for Mirrored {
    type Error = ReadError;

    async fn read(&mut self) -> Result<Option<(i32, i32)>, ReadError> {
        Ok(self.0.read().await?.map(|(x, y)| (WIDTH as i32 - 1 - x, HEIGHT as i32 - 1 - y)))
    }
}

/// Resets the controller, logs whether it answered, then follows it. Without
/// an answer the gauge still runs; touch just won't work.
#[embassy_executor::task]
pub async fn touch_task(i2c: SharedI2c, reset: Output<'static>, int: Input<'static>) {
    let mut cst = Cst9217::new(i2c, reset).await;
    match cst.check_code().await {
        Ok(code) if code >> 16 == 0xCACA => info!("touch: CST92xx, check code {code:08x}"),
        Ok(code) => warn!("touch: unexpected check code {code:08x}"),
        Err(e) => warn!("touch: controller not answering ({e:?})"),
    }
    touch::run(Mirrored(cst), int).await
}
