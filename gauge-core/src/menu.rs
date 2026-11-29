//! The touch menu: a column of large buttons over a dimmed gauge.

use crate::canvas::Canvas;
use crate::color::{self, Color};
use crate::dial::{CX, CY};
use crate::font::{self, Align};
use crate::gauges::GaugeKind;
use crate::geom::{Rect, SCREEN};
use crate::px;
use crate::raster::{self, coverage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Gauge(GaugeKind),
    Demo,
}

pub const ITEMS: [MenuItem; 4] = [
    MenuItem::Gauge(GaugeKind::Boost),
    MenuItem::Gauge(GaugeKind::OilTemp),
    MenuItem::Gauge(GaugeKind::Tach),
    MenuItem::Demo,
];

// Sizes at the 480 px design size, scaled to the panel.
const BUTTON_HALF_W: f32 = px(150.0);
const BUTTON_HALF_H: f32 = px(36.0);
/// Four buttons at this pitch keep the outer ones' corners inside the round panel.
const BUTTON_PITCH: f32 = px(88.0);
const OUTLINE: f32 = px(2.5);
/// Extra margin around each button that still counts as a hit.
const HIT_SLOP: f32 = px(10.0);
/// How much of the gauge shows through behind the menu (0–255).
const BACKDROP_KEEP: u8 = 56;

fn center(i: usize) -> (f32, f32) {
    (CX, CY + (i as f32 - (ITEMS.len() - 1) as f32 / 2.0) * BUTTON_PITCH)
}

/// The pixel at the center of `item`'s button.
pub fn button_center(item: MenuItem) -> (i32, i32) {
    let i = ITEMS.iter().position(|&it| it == item).expect("menu item");
    let (x, y) = center(i);
    (x as i32, y as i32)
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
            MenuItem::Gauge(GaugeKind::Tach) => ("TACHOMETER", active == GaugeKind::Tach, color::AZURE),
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
        for item in ITEMS {
            let (x, y) = button_center(item);
            assert_eq!(hit_test(x, y), Some(item));
        }
        // Near the right end of the DEMO button.
        let (x, y) = button_center(MenuItem::Demo);
        assert_eq!(hit_test(x + crate::px_i(140.0), y), Some(MenuItem::Demo));
        // Above the buttons, and to their left.
        let (cx, cy) = (CX as i32, CY as i32);
        assert_eq!(hit_test(cx, crate::px_i(30.0)), None);
        assert_eq!(hit_test(crate::px_i(20.0), cy), None);
    }

    #[test]
    fn buttons_fit_on_the_round_panel() {
        // Each button is a stadium: half circles centered BUTTON_HALF_W − BUTTON_HALF_H
        // either side of its center. Their outer edge must stay inside the panel.
        let r = crate::WIDTH.min(crate::HEIGHT) as f32 / 2.0;
        for i in 0..ITEMS.len() {
            let (_, cy) = center(i);
            let (dx, dy) = (BUTTON_HALF_W - BUTTON_HALF_H, (cy - CY).abs());
            let reach = libm::sqrtf(dx * dx + dy * dy) + BUTTON_HALF_H;
            assert!(reach < r - px(4.0), "button {i} reaches {reach:.1} px of {r}");
        }
    }
}
