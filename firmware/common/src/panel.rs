//! What the frame loop needs from a board's display, and the init-sequence
//! steps panel drivers share.

use gauge_core::geom::Rect;

#[allow(async_fn_in_trait, reason = "one cooperative executor; no Send futures needed")]
pub trait Panel {
    /// Counters printed at the end of the periodic log line.
    type Stats: core::fmt::Display;
    /// The WIDTH×HEIGHT RGB565 frame being drawn. It always holds what is on screen.
    fn back_pixels(&mut self) -> &mut [u16];
    /// Shows what changed. `dirty` may be empty; a panel may still update the
    /// screen then, e.g. to move the picture.
    async fn present(&mut self, dirty: &[Rect]);
    /// 0–100, of all the panel can do: 0 is off. (0% on the menu is not:
    /// see `gauge_core::brightness::Profile`.)
    async fn set_brightness(&mut self, pct: u8);
    /// Counters since the previous call (or since start-up).
    fn stats_since_last(&mut self) -> Self::Stats;
}

/// One step of a panel controller's init sequence.
pub enum Step {
    /// A command byte and its parameters.
    Cmd(u8, &'static [u8]),
    DelayMs(u64),
}
