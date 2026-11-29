//! Board-level wiring of the Waveshare ESP32-S3-Touch-LCD-2.1: the shared I2C
//! bus and the TCA9554 I/O expander that drives the panel, touch and buzzer
//! control lines.

use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
use embassy_time::Timer;
use embedded_hal_async::i2c::I2c as _;
use esp_hal::{Async, i2c::master::I2c};

/// The one I2C bus (SDA GPIO15, SCL GPIO7). It carries the expander (0x20),
/// touch controller (0x15), RTC (0x51), IMU (0x6B) and, on the external I2C
/// connector, the ADS1115 sensor ADC (0x48).
pub type I2cBus = Mutex<CriticalSectionRawMutex, I2c<'static, Async>>;
/// A handle to the shared bus; each driver gets its own.
pub type SharedI2c = I2cDevice<'static, CriticalSectionRawMutex, I2c<'static, Async>>;
pub type I2cError = <SharedI2c as embedded_hal_async::i2c::ErrorType>::Error;

/// TCA9554 pins. The schematic calls them EXIO1–EXIO8; they are bits 0–7.
pub mod exio {
    pub const LCD_RST: u8 = 1 << 0;
    pub const TP_RST: u8 = 1 << 1;
    pub const LCD_CS: u8 = 1 << 2;
    pub const SD_CS: u8 = 1 << 3;
    pub const BUZZER: u8 = 1 << 7;
    /// EXIO5–7 are interrupt lines from the IMU and RTC.
    pub const INPUTS: u8 = 0b0111_0000;
}

pub struct Expander {
    i2c: SharedI2c,
    out: u8,
}

impl Expander {
    const ADDR: u8 = 0x20;
    const REG_OUTPUT: u8 = 0x01;
    const REG_CONFIG: u8 = 0x03;

    /// Sets the output levels first (resets and chip selects released, buzzer
    /// off) and only then turns the pins into outputs. After power-on the
    /// output register is 0xFF, so doing it the other way round chirps the
    /// buzzer.
    pub async fn new(mut i2c: SharedI2c) -> Result<Self, I2cError> {
        let out = exio::LCD_RST | exio::TP_RST | exio::LCD_CS | exio::SD_CS;
        debug_assert_eq!(out & exio::BUZZER, 0);
        i2c.write(Self::ADDR, &[Self::REG_OUTPUT, out]).await?;
        i2c.write(Self::ADDR, &[Self::REG_CONFIG, exio::INPUTS]).await?;
        Ok(Self { i2c, out })
    }

    pub async fn set(&mut self, pins: u8, high: bool) -> Result<(), I2cError> {
        if high {
            self.out |= pins;
        } else {
            self.out &= !pins;
        }
        self.i2c.write(Self::ADDR, &[Self::REG_OUTPUT, self.out]).await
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
