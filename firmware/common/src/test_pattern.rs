//! Color bars and alignment marks instead of the gauge, for bringing up a new
//! board: checks color order, alignment, missing bits and that nothing drifts.

use embassy_time::Timer;
use gauge_core::{
    HEIGHT,
    WIDTH,
    color::{self, rgb},
    geom::SCREEN,
};
use log::info;

use crate::panel::Panel;

/// Shows the test pattern forever, logging the panel's counters every 5 s.
pub async fn show(panel: &mut impl Panel, brightness_pct: u8) -> ! {
    draw(panel.back_pixels());
    panel.present(&[SCREEN]).await;
    panel.set_brightness(brightness_pct).await;
    info!("showing test pattern; first frame: {}", panel.stats_since_last());
    loop {
        Timer::after_secs(5).await;
        info!("last 5 s: {}", panel.stats_since_last());
    }
}

/// Color bars, a one-pixel border circle and center cross, over a grey ramp.
fn draw(px: &mut [u16]) {
    const BARS: [u16; 8] =
        [color::WHITE, rgb(255, 255, 0), rgb(0, 255, 255), rgb(0, 255, 0), rgb(255, 0, 255), rgb(255, 0, 0), rgb(0, 0, 255), color::BLACK];
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (dx, dy) = (x as i32 * 2 - WIDTH as i32 + 1, y as i32 * 2 - HEIGHT as i32 + 1);
            let r2 = dx * dx + dy * dy;
            let edge = (WIDTH as i32 - 3) * (WIDTH as i32 - 3);
            let on_border = r2 >= edge && r2 <= WIDTH as i32 * WIDTH as i32;
            let on_cross = x == WIDTH / 2 || y == HEIGHT / 2;
            px[y * WIDTH + x] = if on_border || on_cross {
                color::WHITE
            } else if y < HEIGHT / 2 {
                BARS[x * BARS.len() / WIDTH]
            } else {
                // Grey ramp to check for missing bits.
                let v = (x * 255 / WIDTH) as u8;
                rgb(v, v, v)
            };
        }
    }
}
