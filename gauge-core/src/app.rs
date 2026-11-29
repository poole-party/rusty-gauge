//! The app state machine: which gauge is showing, the menu, and demo mode.
//!
//! The firmware calls [`App::tap`] for each tap and [`App::frame`] at a fixed
//! rate with the latest sensor readings. `frame` draws into the framebuffer and
//! returns the area that changed so the caller can flush just that.

use crate::canvas::Canvas;
use crate::demo;
use crate::gauges::GaugeKind;
use crate::geom::{Rect, SCREEN};
use crate::menu::{self, MenuItem};
use crate::render::{Renderer, View};

/// The readout changes at most this often, so the digits stay legible.
pub const READOUT_INTERVAL_MS: u64 = 100;
/// The menu closes itself after this long without a tap.
pub const MENU_TIMEOUT_MS: u64 = 8_000;

/// Latest filtered sensor values; `None` means no valid reading.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Readings {
    pub oil_temp_f: Option<f32>,
    pub boost_psi: Option<f32>,
    pub rpm: Option<f32>,
}

impl Readings {
    pub fn get(&self, kind: GaugeKind) -> Option<f32> {
        match kind {
            GaugeKind::OilTemp => self.oil_temp_f,
            GaugeKind::Boost => self.boost_psi,
            GaugeKind::Tach => self.rpm,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Screen {
    Gauge,
    Menu { opened_ms: u64, drawn: bool },
}

pub struct App {
    gauge: GaugeKind,
    demo: bool,
    demo_start_ms: u64,
    screen: Screen,
    readout_value: Option<f32>,
    readout_updated_ms: Option<u64>,
}

impl App {
    /// Starts on `gauge` with demo mode off.
    pub fn new(gauge: GaugeKind) -> Self {
        Self { gauge, demo: false, demo_start_ms: 0, screen: Screen::Gauge, readout_value: None, readout_updated_ms: None }
    }

    pub fn gauge(&self) -> GaugeKind {
        self.gauge
    }

    pub fn demo(&self) -> bool {
        self.demo
    }

    pub fn menu_open(&self) -> bool {
        matches!(self.screen, Screen::Menu { .. })
    }

    /// Handles a tap. Returns the newly selected gauge when the selection
    /// changed, so the caller can persist it.
    pub fn tap(&mut self, x: i32, y: i32, now_ms: u64) -> Option<GaugeKind> {
        match self.screen {
            Screen::Gauge => {
                self.screen = Screen::Menu { opened_ms: now_ms, drawn: false };
                None
            }
            Screen::Menu { .. } => {
                self.close_menu();
                match menu::hit_test(x, y) {
                    Some(MenuItem::Gauge(kind)) if kind != self.gauge => {
                        self.gauge = kind;
                        self.demo_start_ms = now_ms;
                        self.readout_updated_ms = None;
                        Some(kind)
                    }
                    Some(MenuItem::Demo) => {
                        self.demo = !self.demo;
                        self.demo_start_ms = now_ms;
                        self.readout_updated_ms = None;
                        None
                    }
                    _ => None,
                }
            }
        }
    }

    /// Turns demo mode on or off directly; the sweep starts from the bottom.
    pub fn set_demo(&mut self, on: bool, now_ms: u64) {
        self.demo = on;
        self.demo_start_ms = now_ms;
        self.readout_updated_ms = None;
    }

    fn close_menu(&mut self) {
        self.screen = Screen::Gauge;
    }

    /// The value the gauge shows at `now_ms`: the demo sweep or the sensor.
    pub fn value(&self, now_ms: u64, readings: &Readings) -> Option<f32> {
        if self.demo {
            let spec = self.gauge.spec();
            Some(demo::sweep(now_ms.saturating_sub(self.demo_start_ms), spec.min(), spec.max()))
        } else {
            readings.get(self.gauge)
        }
    }

    /// Advances one frame and draws it. Returns the area of `cv` that changed.
    pub fn frame(&mut self, now_ms: u64, readings: &Readings, r: &mut Renderer, cv: &mut Canvas) -> Rect {
        if let Screen::Menu { opened_ms, drawn } = self.screen {
            if now_ms.saturating_sub(opened_ms) >= MENU_TIMEOUT_MS {
                self.close_menu();
            } else if drawn {
                return Rect::EMPTY;
            } else {
                // The menu dims what's on screen, so bring the gauge up to date first.
                self.draw_gauge(now_ms, readings, r, cv);
                menu::draw(cv, self.gauge, self.demo);
                r.invalidate();
                self.screen = Screen::Menu { opened_ms, drawn: true };
                return SCREEN;
            }
        }
        self.draw_gauge(now_ms, readings, r, cv)
    }

    fn draw_gauge(&mut self, now_ms: u64, readings: &Readings, r: &mut Renderer, cv: &mut Canvas) -> Rect {
        let spec = self.gauge.spec();
        let value = self.value(now_ms, readings);
        let due = self.readout_updated_ms.is_none_or(|t| now_ms.saturating_sub(t) >= READOUT_INTERVAL_MS);
        // A fault shows immediately rather than waiting for the next readout tick.
        if due || value.is_none() != self.readout_value.is_none() {
            self.readout_value = value;
            self.readout_updated_ms = Some(now_ms);
        }
        r.draw(cv, spec, View::new(spec, value, self.readout_value, self.demo))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;
    use crate::{HEIGHT, WIDTH};
    use alloc::boxed::Box;
    use alloc::vec;

    fn setup() -> (App, Renderer, alloc::vec::Vec<Color>) {
        let face = Box::leak(vec![0u16; WIDTH * HEIGHT].into_boxed_slice());
        (App::new(GaugeKind::OilTemp), Renderer::new(face), vec![0u16; WIDTH * HEIGHT])
    }

    #[test]
    fn tap_opens_menu_and_buttons_act() {
        let (mut app, mut r, mut fb) = setup();
        let rd = Readings { oil_temp_f: Some(180.0), boost_psi: Some(3.0), rpm: Some(2500.0) };
        let mut frame = |app: &mut App, t| app.frame(t, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));

        assert_eq!(frame(&mut app, 0), SCREEN);
        assert!(!app.menu_open());

        let boost = menu::button_center(MenuItem::Gauge(GaugeKind::Boost));
        let demo = menu::button_center(MenuItem::Demo);
        let (cx, cy) = (WIDTH as i32 / 2, HEIGHT as i32 / 2);

        // Tap anywhere opens the menu; the next frame draws it once.
        assert_eq!(app.tap(cx, HEIGHT as i32 * 5 / 6, 100), None);
        assert!(app.menu_open());
        assert_eq!(frame(&mut app, 110), SCREEN);
        assert_eq!(frame(&mut app, 140), Rect::EMPTY);

        // Choosing BOOST switches gauges, reports the change and closes the menu.
        assert_eq!(app.tap(boost.0, boost.1, 200), Some(GaugeKind::Boost));
        assert_eq!(app.gauge(), GaugeKind::Boost);
        assert!(!app.menu_open());
        assert_eq!(frame(&mut app, 210), SCREEN);

        // And TACH.
        let tach = menu::button_center(MenuItem::Gauge(GaugeKind::Tach));
        app.tap(10, 10, 250);
        assert_eq!(app.tap(tach.0, tach.1, 260), Some(GaugeKind::Tach));
        assert_eq!(app.value(270, &rd), Some(2500.0));
        app.tap(10, 10, 280);
        app.tap(boost.0, boost.1, 290);

        // Demo toggles on and off without changing the gauge.
        app.tap(10, 10, 300);
        assert_eq!(app.tap(demo.0, demo.1, 310), None);
        assert!(app.demo());
        app.tap(10, 10, 400);
        app.tap(demo.0, demo.1, 410);
        assert!(!app.demo());

        // Tapping outside the buttons just closes the menu.
        app.tap(10, 10, 500);
        assert_eq!(app.tap(cx / 8, cy, 510), None);
        assert!(!app.menu_open());
        assert_eq!(app.gauge(), GaugeKind::Boost);
    }

    #[test]
    fn menu_times_out() {
        let (mut app, mut r, mut fb) = setup();
        let rd = Readings::default();
        app.tap(1, 1, 1000);
        app.frame(1010, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        assert!(app.menu_open());
        app.frame(1000 + MENU_TIMEOUT_MS - 1, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        assert!(app.menu_open());
        let dirty = app.frame(1000 + MENU_TIMEOUT_MS, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        assert!(!app.menu_open());
        assert_eq!(dirty, SCREEN);
    }

    #[test]
    fn demo_sweeps_from_turn_on_time() {
        let (mut app, _, _) = setup();
        app.tap(1, 1, 5_000);
        let (x, y) = menu::button_center(MenuItem::Demo);
        app.tap(x, y, 5_000);
        let rd = Readings::default();
        assert_eq!(app.value(5_000, &rd), Some(120.0));
        assert_eq!(app.value(20_000, &rd), Some(320.0));
        assert_eq!(app.value(35_000, &rd), Some(120.0));
    }

    #[test]
    fn readout_is_throttled() {
        let (mut app, mut r, mut fb) = setup();
        let mut cv_frame = |app: &mut App, t, v| {
            let rd = Readings { oil_temp_f: Some(v), ..Default::default() };
            app.frame(t, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
            app.readout_value
        };
        assert_eq!(cv_frame(&mut app, 0, 150.0), Some(150.0));
        assert_eq!(cv_frame(&mut app, 33, 151.0), Some(150.0));
        assert_eq!(cv_frame(&mut app, 100, 152.0), Some(152.0));
    }
}
