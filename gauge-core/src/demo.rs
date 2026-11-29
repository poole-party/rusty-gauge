//! Demo mode: sweep the whole scale up and back down every 30 seconds.

pub const PERIOD_MS: u64 = 30_000;

/// Triangle wave: 0 at the start of each period, 1 halfway, back to 0 at the end.
pub fn triangle(elapsed_ms: u64) -> f32 {
    let phase = (elapsed_ms % PERIOD_MS) as f32 / PERIOD_MS as f32;
    if phase < 0.5 { 2.0 * phase } else { 2.0 - 2.0 * phase }
}

/// Demo value `elapsed_ms` into the sweep, from `min` up to `max` and back.
pub fn sweep(elapsed_ms: u64, min: f32, max: f32) -> f32 {
    min + (max - min) * triangle(elapsed_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_range_and_back_in_thirty_seconds() {
        assert_eq!(sweep(0, 120.0, 320.0), 120.0);
        assert_eq!(sweep(15_000, 120.0, 320.0), 320.0);
        assert_eq!(sweep(30_000, 120.0, 320.0), 120.0);
        assert_eq!(sweep(7_500, -15.0, 10.0), -2.5);
        assert_eq!(sweep(22_500, -15.0, 10.0), -2.5);
        // Continuous across the period boundary.
        assert!((sweep(29_999, 0.0, 1.0) - sweep(30_001, 0.0, 1.0)).abs() < 1e-3);
    }
}
