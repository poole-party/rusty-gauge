//! Platform-independent core of the rusty-gauge firmware.
//!
//! Everything that doesn't touch hardware lives here: sensor conversions, gauge
//! definitions, the software renderer, the touch menu and the app state machine.
//! It is `no_std` (with `alloc`) so the firmware can use it, and it is unit-tested
//! and driven by the desktop simulator on the host.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod app;
pub mod canvas;
pub mod color;
pub mod demo;
pub mod dial;
pub mod font;
pub mod gauges;
pub mod geom;
pub mod menu;
pub mod raster;
pub mod render;
pub mod sensor;
pub mod touch;

/// Panel width in pixels.
pub const WIDTH: usize = 480;
/// Panel height in pixels.
pub const HEIGHT: usize = 480;
