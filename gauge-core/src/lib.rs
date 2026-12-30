//! Platform-independent core of the rusty-gauge firmware.
//!
//! Everything that doesn't touch hardware lives here: sensor conversions, CAN decoding, gauge
//! definitions, the software renderer, the touch menu and the app state machine. So do the
//! frames between the hub and the displays and every rule for when a display or the hub may
//! transmit ([`link`], [`obd`], [`hub`]), so those rules get host tests.
//! It is `no_std` (with `alloc`) so the firmware, the displays' and the hub's, can use it, and
//! it is unit-tested and driven by the desktop simulator on the host.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

mod display_size;
mod panel_size;

pub mod app;
pub mod brightness;
pub mod can;
pub mod canvas;
pub mod color;
pub mod cst9217;
pub mod demo;
pub mod dial;
pub mod font;
pub mod gauges;
pub mod geom;
pub mod hub;
pub mod link;
pub mod menu;
pub mod mixture;
pub mod obd;
pub mod pixel_shift;
pub mod raster;
pub mod render;
pub mod saved;
pub mod sensor;
pub mod shift;
pub mod touch;
pub mod window;

pub use display_size::{DESIGN_SIZE, HEIGHT, SCALE, WIDTH};

/// A length from the 480 px design, in this panel's pixels.
pub const fn px(design: f32) -> f32 {
    design * SCALE
}

/// [`px`], rounded to whole pixels.
pub const fn px_i(design: f32) -> i32 {
    let v = design * SCALE;
    (if v < 0.0 { v - 0.5 } else { v + 0.5 }) as i32
}
