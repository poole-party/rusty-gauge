//! Firmware shared by every rusty-gauge board: the frame loop, the sensor, CAN
//! and touch tasks, the settings store, and drivers for the chips the boards
//! use.
//!
//! Each board is its own binary crate under `boards/`, which wires these up
//! to its pins. The chip is chosen with a feature (`esp32s3`).

#![no_std]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]

extern crate alloc;

pub mod can;
pub mod co5300;
pub mod cst820;
pub mod cst9217;
pub mod esp_adc;
pub mod gauge_loop;
pub mod i2c;
pub mod panel;
pub mod psram;
#[cfg(feature = "rgb")]
pub mod rgb;
pub mod sensors;
pub mod settings;
pub mod st7701;
pub mod tca9554;
pub mod test_pattern;
pub mod touch;
