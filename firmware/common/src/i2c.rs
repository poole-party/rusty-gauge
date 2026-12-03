//! The shared I2C bus. One bus carries the touch controller, the I/O expander
//! and the other on-board chips; each driver gets its own handle to it.

use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
use esp_hal::{Async, i2c::master::I2c};

/// The bus, behind an async mutex.
pub type I2cBus = Mutex<CriticalSectionRawMutex, I2c<'static, Async>>;
/// A handle to the shared bus; each driver gets its own.
pub type SharedI2c = I2cDevice<'static, CriticalSectionRawMutex, I2c<'static, Async>>;
pub type I2cError = <SharedI2c as embedded_hal_async::i2c::ErrorType>::Error;
