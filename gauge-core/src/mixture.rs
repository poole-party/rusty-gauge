//! The mixture gauge's lean-under-boost warning.
//!
//! The ring lights red, every segment but the marker, while the mixture is leaner than
//! [`LEAN_AFR`] with boost above [`LEAN_BOOST_PSI`], and for [`LEAN_HOLD_MS`] after that stops
//! being true, so it can't flicker at its threshold. A missing reading never turns it on, but
//! doesn't cut the hold short either: a warning already on stays on for the rest of its
//! [`LEAN_HOLD_MS`].
//!
//! Tip-in caveat: the mixture reading trails boost by roughly 0.1-0.2 s (a little more with the
//! hub in between), and at light boost the tune may not yet be rich, so at 1 psi the ring can
//! flash red as boost builds. All three numbers are first guesses, to tune after driving: a
//! higher boost threshold, or a delay before turning on, if it flashes.

use crate::demo;

/// The warning needs the mixture leaner than this, in AFR.
pub const LEAN_AFR: f32 = 12.0;
/// ... with boost above this, in psi.
pub const LEAN_BOOST_PSI: f32 = 1.0;
/// It stays on this long after the condition clears.
pub const LEAN_HOLD_MS: u64 = 500;
/// In demo mode it shows this long, centered on the sweep's lean end.
pub const DEMO_WARNING_MS: u64 = 2000;

/// The live warning: the lean-under-boost condition, held for [`LEAN_HOLD_MS`].
#[derive(Clone, Copy, Debug, Default)]
pub struct LeanWarning {
    /// When the condition last held.
    last_ms: Option<u64>,
}

impl LeanWarning {
    pub const fn new() -> Self {
        Self { last_ms: None }
    }

    /// Whether the warning is on at `now_ms`, given the readings of this frame.
    pub fn update(&mut self, afr: Option<f32>, boost_psi: Option<f32>, now_ms: u64) -> bool {
        if let (Some(afr), Some(boost)) = (afr, boost_psi)
            && afr > LEAN_AFR
            && boost > LEAN_BOOST_PSI
        {
            self.last_ms = Some(now_ms);
        }
        self.last_ms.is_some_and(|t| now_ms.saturating_sub(t) < LEAN_HOLD_MS)
    }
}

/// Whether the demo warning is on `elapsed_ms` into the sweep: for [`DEMO_WARNING_MS`] around
/// the middle of each period, where the marker is at the lean end. It ignores the readings.
pub fn demo_warning(elapsed_ms: u64) -> bool {
    let half = demo::PERIOD_MS / 2;
    (half - DEMO_WARNING_MS / 2..half + DEMO_WARNING_MS / 2).contains(&(elapsed_ms % demo::PERIOD_MS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_warning_needs_a_lean_mixture_and_boost() {
        let mut w = LeanWarning::new();
        assert!(w.update(Some(12.8), Some(5.0), 0));
        let mut w = LeanWarning::new();
        assert!(!w.update(Some(12.0), Some(5.0), 0)); // above 12.0, not at it
        assert!(!w.update(Some(12.8), Some(1.0), 0)); // above 1.0 psi, not at it
        assert!(!w.update(None, Some(5.0), 0));
        assert!(!w.update(Some(12.8), None, 0));
    }

    #[test]
    fn the_warning_holds_500_ms_after_the_condition_clears() {
        let mut w = LeanWarning::new();
        assert!(w.update(Some(12.8), Some(5.0), 1_000));
        assert!(w.update(Some(11.5), Some(5.0), 1_100));
        assert!(w.update(None, None, 1_499));
        assert!(!w.update(Some(11.5), Some(5.0), 1_500));
    }

    #[test]
    fn the_demo_warning_shows_from_14_to_16_s_of_each_sweep() {
        assert!(!demo_warning(0));
        assert!(!demo_warning(13_999));
        assert!(demo_warning(14_000));
        assert!(demo_warning(15_999));
        assert!(!demo_warning(16_000));
        assert!(demo_warning(30_000 + 15_000)); // every period
    }
}
