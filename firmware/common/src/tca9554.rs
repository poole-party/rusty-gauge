//! TCA9554 8-bit I2C I/O expander. Which pin does what is up to the board.

use embassy_time::Timer;
use embedded_hal_async::i2c::I2c as _;

use crate::i2c::{I2cError, SharedI2c};

pub struct Tca9554 {
    i2c: SharedI2c,
    addr: u8,
    out: u8,
}

impl Tca9554 {
    /// The address with A2–A0 tied low.
    pub const DEFAULT_ADDR: u8 = 0x20;
    const REG_OUTPUT: u8 = 0x01;
    const REG_CONFIG: u8 = 0x03;

    /// Sets the output levels `out` first and only then turns every pin not in
    /// `inputs` into an output. After power-on the output register is 0xFF, so
    /// doing it the other way round drives every output high for a moment
    /// (on the 2.1" board, that chirps the buzzer).
    pub async fn new(mut i2c: SharedI2c, addr: u8, out: u8, inputs: u8) -> Result<Self, I2cError> {
        i2c.write(addr, &[Self::REG_OUTPUT, out]).await?;
        i2c.write(addr, &[Self::REG_CONFIG, inputs]).await?;
        Ok(Self { i2c, addr, out })
    }

    pub async fn set(&mut self, pins: u8, high: bool) -> Result<(), I2cError> {
        if high {
            self.out |= pins;
        } else {
            self.out &= !pins;
        }
        self.i2c.write(self.addr, &[Self::REG_OUTPUT, self.out]).await
    }

    /// Drives `pins` low for `low_ms`, then high, then waits `settle_ms`.
    pub async fn pulse_low(&mut self, pins: u8, low_ms: u64, settle_ms: u64) -> Result<(), I2cError> {
        self.set(pins, false).await?;
        Timer::after_millis(low_ms).await;
        self.set(pins, true).await?;
        Timer::after_millis(settle_ms).await;
        Ok(())
    }
}
