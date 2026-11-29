//! The touch menu: three large buttons over a dimmed gauge.

use crate::canvas::Canvas;
use crate::color::{self, Color};
use crate::dial::{CX, CY};
use crate::font::{self, Align};
use crate::gauges::GaugeKind;
use crate::geom::{Rect, SCREEN};
use crate::raster::{self, coverage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Gauge(GaugeKind),
    Demo,
}

pub const ITEMS: [MenuItem; 3] = [MenuItem::Gauge(GaugeKind::Boost), MenuItem::Gauge(GaugeKind::OilTemp), MenuItem::Demo];

const BUTTON_HALF_W: f32 = 150.0;
const BUTTON_HALF_H: f32 = 36.0;
const BUTTON_PITCH: f32 = 96.0;
const OUTLINE: f32 = 2.5;
/// Extra margin around each button that still counts as a hit.
const HIT_SLOP: f32 = 10.0;
/// How much of the gauge shows through behind the menu (0–255).
const BACKDROP_KEEP: u8 = 56;

fn center(i: usize) -> (f32, f32) {
    (CX, CY + (i as f32 - 1.0) * BUTTON_PITCH)
}

/// The button under `(x, y)`, if any.
pub fn hit_test(x: i32, y: i32) -> Option<MenuItem> {
    let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
    ITEMS.iter().enumerate().find_map(|(i, &item)| {
        let (cx, cy) = center(i);
        let inside = (x - cx).abs() <= BUTTON_HALF_W + HIT_SLOP && (y - cy).abs() <= BUTTON_HALF_H + HIT_SLOP;
        inside.then_some(item)
    })
}

/// Dims whatever is on screen and draws the menu over it.
pub fn draw(cv: &mut Canvas, active: GaugeKind, demo: bool) {
    cv.dim(SCREEN, BACKDROP_KEEP);
    for (i, item) in ITEMS.iter().enumerate() {
        let (label, highlighted, accent) = match *item {
            MenuItem::Gauge(GaugeKind::Boost) => ("BOOST", active == GaugeKind::Boost, color::AZURE),
            MenuItem::Gauge(GaugeKind::OilTemp) => ("OIL TEMP", active == GaugeKind::OilTemp, color::AZURE),
            MenuItem::Demo => (if demo { "DEMO: ON" } else { "DEMO: OFF" }, demo, color::GOLD),
        };
        draw_button(cv, center(i), label, highlighted, accent);
    }
}

fn draw_button(cv: &mut Canvas, (cx, cy): (f32, f32), label: &str, highlighted: bool, accent: Color) {
    let (fill, edge, text) =
        if highlighted { (accent, accent, color::BLACK) } else { (color::MENU_FILL, color::MENU_OUTLINE, color::WHITE) };
    let bounds = Rect::bounding(cx - BUTTON_HALF_W, cy - BUTTON_HALF_H, cx + BUTTON_HALF_W, cy + BUTTON_HALF_H).expand(2);
    cv.shade(bounds, SCREEN, |x, y| {
        let d = raster::sdf_round_rect(x, y, cx, cy, BUTTON_HALF_W, BUTTON_HALF_H, BUTTON_HALF_H);
        let a = coverage(d);
        if a == 0 {
            return None;
        }
        // Outline where within OUTLINE px of the edge, fill inside that.
        let inner = coverage(d + OUTLINE);
        Some((color::blend(edge, fill, inner), a))
    });
    let baseline = cy as i32 + font::MENU.cap_height / 2;
    font::MENU.draw(cv, label, cx as i32, baseline, Align::Center, text, SCREEN);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_testing() {
        assert_eq!(hit_test(240, 240 - 96), Some(MenuItem::Gauge(GaugeKind::Boost)));
        assert_eq!(hit_test(240, 240), Some(MenuItem::Gauge(GaugeKind::OilTemp)));
        assert_eq!(hit_test(380, 240 + 96), Some(MenuItem::Demo));
        assert_eq!(hit_test(240, 30), None);
        assert_eq!(hit_test(20, 240), None);
    }
}
