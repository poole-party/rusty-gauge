//! Choosing the panel size at build time.
//!
//! The build script reads [`ENV_VAR`] (`<width>x<height>`, [`DEFAULT`] when
//! unset) and generates `WIDTH` and `HEIGHT`; the font rasterizer and the
//! library both size everything from them. This file is compiled into both
//! `build.rs` and the `no_std` library, so it uses only `core`.

#![allow(dead_code, reason = "parse is used by build.rs and the tests")]

/// The panel size the layout was designed at.
pub const DESIGN_SIZE: f32 = 480.0;

/// The panel size when [`ENV_VAR`] isn't set.
pub const DEFAULT: (usize, usize) = (480, 480);

/// The build variable that sets the panel size, e.g. `466x466`.
pub const ENV_VAR: &str = "GAUGE_PANEL_SIZE";

/// Parses `<width>x<height>` (decimal, lowercase `x`, surrounding whitespace
/// ignored).
pub fn parse(s: &str) -> Result<(usize, usize), &'static str> {
    let (w, h) = s.trim().split_once('x').ok_or("no x between width and height")?;
    let side = |v: &str| -> Result<usize, &'static str> {
        if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
            return Err("width and height must be whole numbers");
        }
        match v.parse::<usize>() {
            Ok(0) => Err("width and height must be at least 1"),
            Ok(n) => Ok(n),
            Err(_) => Err("width or height is too large"),
        }
    };
    Ok((side(w)?, side(h)?))
}

/// Design lengths are multiplied by this. It follows the panel's shorter
/// side, so the round dial always fits.
pub const fn scale(width: usize, height: usize) -> f32 {
    (if width < height { width } else { height }) as f32 / DESIGN_SIZE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_square_and_rectangular_sizes() {
        assert_eq!(parse("480x480"), Ok((480, 480)));
        assert_eq!(parse("466x466"), Ok((466, 466)));
        assert_eq!(parse("800x480"), Ok((800, 480)));
        assert_eq!(parse(" 466x466\n"), Ok((466, 466)));
    }

    #[test]
    fn rejects_malformed_sizes() {
        for bad in [
            "", "466", "466x", "x466", "0x466", "466x0", "466x466x1", "466X466", "466 x 466", "+466x466", "-466x466",
            "abcx466", "466x466px",
        ] {
            assert!(parse(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn scale_follows_the_shorter_side() {
        assert_eq!(scale(480, 480), 1.0);
        assert!((scale(466, 466) - 466.0 / 480.0).abs() < 1e-6);
        assert_eq!(scale(800, 480), 1.0);
        assert_eq!(scale(480, 240), 0.5);
    }

    #[test]
    fn default_is_the_design_size() {
        assert_eq!(DEFAULT, (480, 480));
        assert_eq!(DESIGN_SIZE, 480.0);
        assert_eq!(ENV_VAR, "GAUGE_PANEL_SIZE");
    }
}
