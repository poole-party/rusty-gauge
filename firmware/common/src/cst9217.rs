//! CST9217 capacitive touch controller (I2C 0x5A), as on the Waveshare
//! ESP32-S3-Touch-AMOLED-1.75.
//!
//! - **Reset:** hold RESET low 10 ms, release it, then wait 50 ms for the
//!   controller to start.
//! - **Chip check:** write `D1 01` (command mode), wait 10 ms, then read 4
//!   bytes from `D1 FC`. A CST92xx answers `0xCACA` in the top 16 bits.
//!   Neither upstream driver leaves command mode, and reports still work.
//! - **Report:** write `D0 00`, read the 15-byte frame (a separate
//!   transaction, as both upstream drivers do), then write `D0 00 AB` to
//!   acknowledge it. The frame is decoded by [`gauge_core::cst9217`].
//!
//! - **Recovery:** after [`RESET_AFTER`] I2C failures in a row (a brown-out
//!   while the engine cranks can leave the controller hung), the controller is
//!   reset, as Waveshare's driver does. A read that gets a frame, fresh or
//!   not, counts as working.
//!
//! Sources: lewisxhe's SensorLib (`TouchDrvCST92xx`), Waveshare's
//! `esp_lcd_touch_cst9217` and Waveshare's BSP for the 1.75" board.

use embassy_embedded_hal::shared_bus::I2cDeviceError;
use embassy_time::Timer;
use embedded_hal_async::i2c::I2c as _;
use esp_hal::{gpio::Output, i2c::master::Error as BusError};
use gauge_core::cst9217::{ACK, FRAME_LEN, NoReport, decode};

use crate::i2c::{I2cError, SharedI2c};

const REG_READ: [u8; 2] = [0xD0, 0x00];
const CMD_MODE: [u8; 2] = [0xD1, 0x01];
const REG_CHECK_CODE: [u8; 2] = [0xD1, 0xFC];
/// I2C failures in a row that get the controller reset.
pub const RESET_AFTER: u8 = 5;

/// Why a report couldn't be read. Either way it says nothing about the finger.
#[derive(Debug)]
pub enum ReadError {
    I2c(I2cError),
    /// The controller had no fresh report.
    NoReport,
}

// Spelled out rather than `I2cError`: coherence doesn't see through that
// alias's associated type, so `From<I2cError>` would clash with `From<T> for T`.
impl From<I2cDeviceError<BusError>> for ReadError {
    fn from(e: I2cError) -> Self {
        Self::I2c(e)
    }
}

impl From<NoReport> for ReadError {
    fn from(_: NoReport) -> Self {
        Self::NoReport
    }
}

pub struct Cst9217 {
    i2c: SharedI2c,
    /// Held high except while resetting the controller. The driver keeps it:
    /// dropping it could release the line and reset the controller.
    reset: Output<'static>,
    /// I2C failures in a row.
    failures: u8,
}

impl Cst9217 {
    pub const ADDR: u8 = 0x5A;

    /// Resets the controller and waits for it to start. `reset` is active low
    /// and should start high.
    pub async fn new(i2c: SharedI2c, reset: Output<'static>) -> Self {
        let mut cst = Self { i2c, reset, failures: 0 };
        cst.pulse_reset().await;
        cst
    }

    /// Holds RESET low 10 ms, then waits 50 ms for the controller to start.
    async fn pulse_reset(&mut self) {
        self.reset.set_low();
        Timer::after_millis(10).await;
        self.reset.set_high();
        Timer::after_millis(50).await;
    }

    /// Puts the controller in command mode and reads its check code. A CST92xx
    /// answers with `0xCACA` in the top 16 bits.
    pub async fn check_code(&mut self) -> Result<u32, I2cError> {
        self.i2c.write(Self::ADDR, &CMD_MODE).await?;
        Timer::after_millis(10).await;
        let mut b = [0u8; 4];
        self.i2c.write(Self::ADDR, &REG_CHECK_CODE).await?;
        self.i2c.read(Self::ADDR, &mut b).await?;
        Ok(u32::from_le_bytes(b))
    }

    /// The first touch point in the controller's own coordinates, or `None`
    /// when nothing is touching. These aren't necessarily the panel's: the
    /// board maps them.
    /// After [`RESET_AFTER`] I2C failures in a row it resets the controller,
    /// which takes 60 ms.
    pub async fn read(&mut self) -> Result<Option<(i32, i32)>, ReadError> {
        let frame = match self.read_frame().await {
            Ok(frame) => frame,
            Err(e) => {
                self.failures += 1;
                if self.failures >= RESET_AFTER {
                    log::warn!("touch: controller not answering; resetting it");
                    self.pulse_reset().await;
                    self.failures = 0;
                }
                return Err(e.into());
            }
        };
        self.failures = 0;
        Ok(decode(&frame)?)
    }

    /// Reads one report frame and acknowledges it.
    async fn read_frame(&mut self) -> Result<[u8; FRAME_LEN], I2cError> {
        let mut frame = [0u8; FRAME_LEN];
        self.i2c.write(Self::ADDR, &REG_READ).await?;
        self.i2c.read(Self::ADDR, &mut frame).await?;
        self.i2c.write(Self::ADDR, &[REG_READ[0], REG_READ[1], ACK]).await?;
        Ok(frame)
    }
}
