//! The panel's resolution, fixed at build time.
//!
//! The build script turns `GAUGE_PANEL_SIZE` (`<width>x<height>`, 480x480 when
//! unset) into [`WIDTH`] and [`HEIGHT`]. Each firmware board sets it in its
//! `.cargo/config.toml`; on the host, set it in the environment to test or
//! simulate another panel.
//!
//! The layout was designed on a 480×480 round panel. Every length in the
//! library is a design-size length multiplied by [`SCALE`], so a panel with a
//! different resolution needs nothing else changed.

// `pub const WIDTH: usize` and `pub const HEIGHT: usize`, in pixels.
include!(concat!(env!("OUT_DIR"), "/display_size.rs"));

pub use crate::panel_size::DESIGN_SIZE;

/// Design lengths are multiplied by this. It follows the panel's shorter side,
/// so the round dial always fits.
pub const SCALE: f32 = crate::panel_size::scale(WIDTH, HEIGHT);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_for_requested_panel_size() {
        let want = match option_env!("GAUGE_PANEL_SIZE") {
            Some(s) => crate::panel_size::parse(s).expect("valid GAUGE_PANEL_SIZE"),
            None => crate::panel_size::DEFAULT,
        };
        assert_eq!((WIDTH, HEIGHT), want);
    }
}
