//! The panel's resolution. The library and its build script (which sizes the
//! fonts) both read this file, so it holds nothing but constants.
//!
//! The layout was designed on a 480×480 round panel. Every length in the
//! library is a design-size length multiplied by [`SCALE`], so a panel with a
//! different resolution only needs [`WIDTH`] and [`HEIGHT`] changed here.

/// Panel width in pixels.
pub const WIDTH: usize = 480;
/// Panel height in pixels.
pub const HEIGHT: usize = 480;

/// The panel size the layout was designed at.
pub const DESIGN_SIZE: f32 = 480.0;

/// Design lengths are multiplied by this. It follows the panel's shorter side,
/// so the round dial always fits.
pub const SCALE: f32 = (if WIDTH < HEIGHT { WIDTH } else { HEIGHT }) as f32 / DESIGN_SIZE;
