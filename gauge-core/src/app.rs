//! The app state machine: which gauge is showing, the menu, and demo mode.
//!
//! The firmware calls [`App::press`], [`App::drag`], [`App::tap`] and
//! [`App::release`] for each touch gesture and [`App::frame`] at a fixed rate
//! with the latest sensor readings. `frame` draws into the framebuffer and
//! returns the area that changed so the caller can flush just that.

use crate::can;
use crate::canvas::Canvas;
use crate::color::Color;
use crate::demo;
use crate::gauges::{GaugeKind, ReadoutStyle, ReadoutValue};
use crate::gear::{self, Gear};
use crate::geom::{Rect, Rects, SCREEN};
use crate::menu::{self, Menu, MenuItem};
use crate::render::{Renderer, View};

/// The readout changes at most this often, so the digits stay legible.
pub const READOUT_INTERVAL_MS: u64 = 100;
/// The menu closes itself after this long with no finger on the screen.
pub const MENU_TIMEOUT_MS: u64 = 8_000;

/// Latest filtered sensor values; `None` means no valid reading.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Readings {
    pub oil_temp_f: Option<f32>,
    /// Manifold absolute pressure, kPa.
    pub map_kpa: Option<f32>,
    /// Barometric (absolute) pressure, kPa.
    pub baro_kpa: Option<f32>,
    pub rpm: Option<f32>,
    pub coolant_f: Option<f32>,
    /// The manual gearbox's gear, for the center of the tach.
    pub gear: Option<Gear>,
}

impl Readings {
    pub fn get(&self, kind: GaugeKind) -> Option<f32> {
        match kind {
            GaugeKind::OilTemp => self.oil_temp_f,
            GaugeKind::Boost => self.boost_psi(),
            GaugeKind::Tach => self.rpm,
            GaugeKind::Coolant => self.coolant_f,
        }
    }

    /// Boost in psi: manifold pressure less barometric pressure. Without both
    /// there is no reading.
    pub fn boost_psi(&self) -> Option<f32> {
        Some(can::boost_psi(self.map_kpa?, self.baro_kpa?))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Screen {
    Gauge,
    Menu {
        menu: Menu,
        /// The menu as it is on screen, once drawn.
        shown: Option<Menu>,
        /// When the menu was opened or last touched.
        touched_ms: u64,
    },
}

pub struct App {
    gauge: GaugeKind,
    demo: bool,
    demo_start_ms: u64,
    screen: Screen,
    /// The options the menu offers.
    menu_items: &'static [MenuItem],
    /// The dimmed gauge behind the open menu, kept to put back from under
    /// the options as they scroll.
    backdrop: &'static mut [Color],
    /// The menu's labels, drawn once and reused as it scrolls.
    labels: menu::Labels,
    /// The menu has been drawn over the gauge, so the renderer's record of
    /// what's on screen is stale once it closes.
    menu_drawn: bool,
    /// A finger is on the screen. The menu doesn't time out meanwhile.
    pressed: bool,
    readout_value: Option<ReadoutValue>,
    readout_updated_ms: Option<u64>,
}

impl App {
    /// Starts on `gauge` with demo mode off. `backdrop` must hold
    /// `WIDTH * HEIGHT` pixels; on the device it lives in PSRAM.
    pub fn new(gauge: GaugeKind, backdrop: &'static mut [Color]) -> Self {
        assert_eq!(backdrop.len(), crate::WIDTH * crate::HEIGHT, "backdrop size");
        Self {
            gauge,
            demo: false,
            demo_start_ms: 0,
            screen: Screen::Gauge,
            menu_items: &menu::ITEMS,
            backdrop,
            labels: menu::Labels::new(),
            menu_drawn: false,
            pressed: false,
            readout_value: None,
            readout_updated_ms: None,
        }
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

    /// Where to tap for `item` on the open menu: the center of its option, if
    /// that is in view.
    pub fn menu_button(&self, item: MenuItem) -> Option<(i32, i32)> {
        match self.screen {
            Screen::Menu { menu, .. } => menu.button_center(item, self.demo),
            Screen::Gauge => None,
        }
    }

    /// Handles a finger touching down.
    pub fn press(&mut self, now_ms: u64) {
        self.pressed = true;
        self.touch_menu(now_ms);
    }

    /// Handles a finger lifting after anything but a tap.
    pub fn release(&mut self, now_ms: u64) {
        self.pressed = false;
        self.touch_menu(now_ms);
    }

    /// Restarts the menu's timeout, if it is open.
    fn touch_menu(&mut self, now_ms: u64) {
        if let Screen::Menu { touched_ms, .. } = &mut self.screen {
            *touched_ms = now_ms;
        }
    }

    /// Handles a tap (which also ends the press). Returns the newly selected
    /// gauge when the selection changed, so the caller can persist it.
    pub fn tap(&mut self, x: i32, y: i32, now_ms: u64) -> Option<GaugeKind> {
        self.pressed = false;
        match self.screen {
            Screen::Gauge => {
                let menu = Menu::with_items(self.menu_items, self.gauge);
                self.screen = Screen::Menu { menu, shown: None, touched_ms: now_ms };
                None
            }
            Screen::Menu { menu, .. } => {
                self.close_menu();
                match menu.hit_test(x, y, self.demo) {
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

    /// Handles a finger dragging `dy` pixels down (negative: up): scrolls the
    /// menu, if it is open, and keeps it open.
    pub fn drag(&mut self, dy: i32, now_ms: u64) {
        if let Screen::Menu { menu, .. } = &mut self.screen {
            menu.drag(dy);
        }
        self.touch_menu(now_ms);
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

    /// What the readout shows at `now_ms`: the gear on the tach (stepping
    /// through the gears with the demo sweep), the gauge's value elsewhere.
    pub fn readout(&self, now_ms: u64, readings: &Readings) -> Option<ReadoutValue> {
        if self.gauge.spec().readout != ReadoutStyle::Gear {
            return self.value(now_ms, readings).map(ReadoutValue::Number);
        }
        let gear = if self.demo {
            Some(gear::demo_gear(demo::triangle(now_ms.saturating_sub(self.demo_start_ms))))
        } else {
            readings.gear
        };
        gear.map(ReadoutValue::Gear)
    }

    /// Advances one frame and draws it. Returns the area of `cv` that changed.
    pub fn frame(&mut self, now_ms: u64, readings: &Readings, r: &mut Renderer, cv: &mut Canvas) -> Rects {
        if let Screen::Menu { touched_ms, .. } = self.screen
            && !self.pressed
            && now_ms.saturating_sub(touched_ms) >= MENU_TIMEOUT_MS
        {
            self.close_menu();
        }
        // Once the menu that was drawn over the gauge is gone (closed, or
        // closed and opened again since the last frame), the renderer's record
        // of the screen no longer holds.
        if self.menu_drawn && !matches!(self.screen, Screen::Menu { shown: Some(_), .. }) {
            r.invalidate();
            self.menu_drawn = false;
        }
        if let Screen::Menu { menu, shown, touched_ms } = self.screen {
            let dirty = match shown {
                None => {
                    // The menu dims what's on screen, so bring the gauge up
                    // to date first. Keep the dimmed gauge for scrolling.
                    self.draw_gauge(now_ms, readings, r, cv);
                    menu::dim(cv);
                    self.backdrop.copy_from_slice(cv.pixels());
                    self.menu_drawn = true;
                    Rects::from(SCREEN)
                }
                Some(old) if old == menu => return Rects::EMPTY,
                Some(old) => {
                    // Scrolled: put back the dimmed gauge where the options
                    // were and now are, then draw them there anew.
                    let dirty = menu.changes(&old, self.gauge, self.demo);
                    for &area in dirty.as_slice() {
                        cv.copy_rect_from(self.backdrop, area);
                    }
                    dirty
                }
            };
            menu.draw(cv, &mut self.labels, self.gauge, self.demo, dirty.as_slice());
            self.screen = Screen::Menu { menu, shown: Some(menu), touched_ms };
            return dirty;
        }
        Rects::from(self.draw_gauge(now_ms, readings, r, cv))
    }

    fn draw_gauge(&mut self, now_ms: u64, readings: &Readings, r: &mut Renderer, cv: &mut Canvas) -> Rect {
        let spec = self.gauge.spec();
        let value = self.value(now_ms, readings);
        let readout = self.readout(now_ms, readings);
        let due = self.readout_updated_ms.is_none_or(|t| now_ms.saturating_sub(t) >= READOUT_INTERVAL_MS);
        // A fault shows immediately rather than waiting for the next readout tick.
        if due || readout.is_none() != self.readout_value.is_none() {
            self.readout_value = readout;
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
        setup_on(GaugeKind::OilTemp)
    }

    fn tach_app() -> (App, Renderer, alloc::vec::Vec<Color>) {
        setup_on(GaugeKind::Tach)
    }

    fn setup_on(kind: GaugeKind) -> (App, Renderer, alloc::vec::Vec<Color>) {
        let face = Box::leak(vec![0u16; WIDTH * HEIGHT].into_boxed_slice());
        let backdrop = Box::leak(vec![0u16; WIDTH * HEIGHT].into_boxed_slice());
        (App::new(kind, backdrop), Renderer::new(face), vec![0u16; WIDTH * HEIGHT])
    }

    #[test]
    fn tap_opens_menu_and_buttons_act() {
        let (mut app, mut r, mut fb) = setup();
        let rd = Readings { oil_temp_f: Some(180.0), map_kpa: Some(122.0), baro_kpa: Some(101.3), rpm: Some(2500.0), coolant_f: Some(195.0), gear: Some(Gear::Forward(3)) };
        let mut frame = |app: &mut App, t| app.frame(t, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT)).bounds();

        assert_eq!(frame(&mut app, 0), SCREEN);
        assert!(!app.menu_open());
        assert_eq!(app.menu_button(MenuItem::Demo), None);

        let (cx, cy) = (WIDTH as i32 / 2, HEIGHT as i32 / 2);
        let button = |app: &App, item| app.menu_button(item).expect("option in view");

        // Tap anywhere opens the menu; the next frame draws it once.
        assert_eq!(app.tap(cx, HEIGHT as i32 * 5 / 6, 100), None);
        assert!(app.menu_open());
        assert_eq!(frame(&mut app, 110), SCREEN);
        assert_eq!(frame(&mut app, 140), Rect::EMPTY);

        // Choosing BOOST switches gauges, reports the change and closes the menu.
        let boost = button(&app, MenuItem::Gauge(GaugeKind::Boost));
        assert_eq!(app.tap(boost.0, boost.1, 200), Some(GaugeKind::Boost));
        assert_eq!(app.gauge(), GaugeKind::Boost);
        assert!(!app.menu_open());
        assert_eq!(frame(&mut app, 210), SCREEN);

        // And TACH.
        app.tap(10, 10, 250);
        let tach = button(&app, MenuItem::Gauge(GaugeKind::Tach));
        assert_eq!(app.tap(tach.0, tach.1, 260), Some(GaugeKind::Tach));
        assert_eq!(app.value(270, &rd), Some(2500.0));
        // And COOLANT.
        app.tap(10, 10, 272);
        let coolant = button(&app, MenuItem::Gauge(GaugeKind::Coolant));
        assert_eq!(app.tap(coolant.0, coolant.1, 274), Some(GaugeKind::Coolant));
        assert_eq!(app.value(276, &rd), Some(195.0));
        // Back to BOOST, at the top of the list.
        app.tap(10, 10, 280);
        app.drag(10_000, 285);
        let boost = button(&app, MenuItem::Gauge(GaugeKind::Boost));
        app.tap(boost.0, boost.1, 290);

        // Demo toggles on and off without changing the gauge. It is at the
        // bottom of the list, a drag away.
        app.tap(10, 10, 300);
        app.drag(-10_000, 305);
        let demo = button(&app, MenuItem::Demo);
        assert_eq!(app.tap(demo.0, demo.1, 310), None);
        assert!(app.demo());
        app.tap(10, 10, 400);
        app.drag(-10_000, 405);
        let demo = button(&app, MenuItem::Demo);
        app.tap(demo.0, demo.1, 410);
        assert!(!app.demo());

        // Tapping outside the buttons just closes the menu.
        app.tap(10, 10, 500);
        assert_eq!(app.tap(WIDTH as i32 * 15 / 16, cy, 510), None);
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
        assert_eq!(dirty.bounds(), SCREEN);
    }

    #[test]
    fn dragging_keeps_the_menu_open() {
        let (mut app, mut r, mut fb) = setup();
        let rd = Readings::default();
        app.tap(1, 1, 1000);
        app.frame(1010, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        app.drag(-10, 5000);
        app.frame(1000 + MENU_TIMEOUT_MS, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        assert!(app.menu_open());
        app.frame(5000 + MENU_TIMEOUT_MS, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        assert!(!app.menu_open());
    }

    #[test]
    fn a_resting_finger_keeps_the_menu_open() {
        let (mut app, mut r, mut fb) = setup();
        let rd = Readings::default();
        let mut frame = |app: &mut App, t| {
            app.frame(t, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
            app.menu_open()
        };
        app.tap(1, 1, 1000);
        frame(&mut app, 1010);
        // A finger rests on the menu without moving, long past the timeout.
        app.press(2000);
        assert!(frame(&mut app, 2000 + 3 * MENU_TIMEOUT_MS));
        // The countdown starts again when it lifts.
        app.release(30_000);
        assert!(frame(&mut app, 30_000 + MENU_TIMEOUT_MS - 1));
        assert!(!frame(&mut app, 30_000 + MENU_TIMEOUT_MS));

        // A press alone also restarts it.
        app.tap(1, 1, 50_000);
        app.press(55_000);
        app.release(55_100);
        assert!(frame(&mut app, 50_000 + MENU_TIMEOUT_MS));
        assert!(!frame(&mut app, 55_100 + MENU_TIMEOUT_MS));
    }

    #[test]
    fn dragging_the_gauge_does_nothing() {
        let (mut app, mut r, mut fb) = setup();
        let rd = Readings::default();
        app.frame(0, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        app.drag(-40, 10);
        assert!(!app.menu_open());
        assert_eq!(app.frame(20, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT)).bounds(), Rect::EMPTY);
    }

    #[test]
    fn scrolling_redraws_the_menu_exactly() {
        // More options than fit, so the menu scrolls.
        static LONG: [MenuItem; 7] = [
            MenuItem::Gauge(GaugeKind::Boost),
            MenuItem::Gauge(GaugeKind::OilTemp),
            MenuItem::Gauge(GaugeKind::Tach),
            MenuItem::Demo,
            MenuItem::Gauge(GaugeKind::Boost),
            MenuItem::Gauge(GaugeKind::OilTemp),
            MenuItem::Gauge(GaugeKind::Tach),
        ];
        let rd = Readings { oil_temp_f: Some(212.0), map_kpa: Some(34.0), baro_kpa: Some(101.6), rpm: Some(3000.0), coolant_f: Some(201.0), gear: Some(Gear::Forward(3)) };
        let open = || {
            let (mut app, mut r, mut fb) = setup();
            app.menu_items = &LONG;
            app.frame(0, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
            app.tap(1, 1, 5);
            (app, r, fb)
        };

        // Scrolled step by step after the menu is drawn...
        let (mut app, mut r, mut fb) = open();
        assert_eq!(app.frame(10, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT)).bounds(), SCREEN);
        let mut t = 10;
        for dy in [-25, -60, -7, 30, -100] {
            app.drag(dy, t);
            t += 10;
            let dirty = app.frame(t, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
            // Only where options were and are, not one box around them all.
            let px: i32 = dirty.as_slice().iter().map(|r| r.width() * r.height()).sum();
            let b = dirty.bounds();
            assert!(dirty.as_slice().len() > 1 && px > 0 && px < b.width() * b.height(), "{dirty:?}");
        }
        // Past the bottom limit nothing moves, so nothing is redrawn.
        app.drag(-10_000, t);
        app.frame(t + 10, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        app.drag(-50, t + 20);
        assert_eq!(app.frame(t + 30, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT)).bounds(), Rect::EMPTY);
        // Back to the top in one go, then partway down.
        const TARGET: i32 = 150;
        app.drag(10_000, t + 40);
        app.frame(t + 50, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        app.drag(-TARGET, t + 60);
        app.frame(t + 70, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));

        // ...looks exactly like the menu drawn at that scroll position in one go.
        let (mut fresh, mut r2, mut fb2) = open();
        fresh.drag(-TARGET, 10);
        fresh.frame(10, &rd, &mut r2, &mut Canvas::new(&mut fb2, WIDTH, HEIGHT));
        let diff = fb.iter().zip(&fb2).position(|(a, b)| a != b);
        assert_eq!(diff.map(|i| (i % WIDTH, i / WIDTH)), None, "first differing pixel");

        // Closing the menu brings the whole gauge back.
        app.tap(WIDTH as i32 - 30, HEIGHT as i32 / 2, t + 80);
        assert_eq!(app.frame(t + 90, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT)).bounds(), SCREEN);
    }

    #[test]
    fn reopening_before_a_frame_redraws_cleanly() {
        let rd = Readings { oil_temp_f: Some(212.0), ..Default::default() };
        // The menu is drawn, then two taps arrive before the next frame: DEMO
        // (closing the menu) and one that opens it again.
        let (mut app, mut r, mut fb) = setup();
        app.frame(0, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        app.tap(1, 1, 5);
        app.frame(10, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        app.drag(-10_000, 15);
        let (x, y) = app.menu_button(MenuItem::Demo).unwrap();
        app.tap(x, y, 20);
        app.tap(1, 1, 25);
        assert_eq!(app.frame(30, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT)).bounds(), SCREEN);

        // The screen matches the same menu opened from scratch.
        let (mut fresh, mut r2, mut fb2) = setup();
        fresh.set_demo(true, 20);
        fresh.tap(1, 1, 25);
        fresh.frame(30, &rd, &mut r2, &mut Canvas::new(&mut fb2, WIDTH, HEIGHT));
        let diff = fb.iter().zip(&fb2).position(|(a, b)| a != b);
        assert_eq!(diff.map(|i| (i % WIDTH, i / WIDTH)), None, "first differing pixel");
    }

    #[test]
    fn demo_sweeps_from_turn_on_time() {
        let (mut app, _, _) = setup();
        app.tap(1, 1, 5_000);
        app.drag(-10_000, 5_000);
        let (x, y) = app.menu_button(MenuItem::Demo).expect("DEMO in view");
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
        let n = |v| Some(ReadoutValue::Number(v));
        assert_eq!(cv_frame(&mut app, 0, 150.0), n(150.0));
        assert_eq!(cv_frame(&mut app, 33, 151.0), n(150.0));
        assert_eq!(cv_frame(&mut app, 100, 152.0), n(152.0));
    }

    #[test]
    fn tach_readout_shows_the_gear() {
        let (app, _, _) = tach_app();
        let rd = Readings { rpm: Some(3000.0), gear: Some(Gear::Forward(3)), ..Default::default() };
        assert_eq!(app.readout(0, &rd), Some(ReadoutValue::Gear(Gear::Forward(3))));
        assert_eq!(app.value(0, &rd), Some(3000.0)); // the bar is still RPM
        let rd = Readings { rpm: Some(3000.0), gear: None, ..Default::default() };
        assert_eq!((app.readout(0, &rd), app.value(0, &rd)), (None, Some(3000.0)));
        let rd = Readings { rpm: None, gear: Some(Gear::Neutral), ..Default::default() };
        assert_eq!((app.readout(0, &rd), app.value(0, &rd)), (Some(ReadoutValue::Gear(Gear::Neutral)), None));
    }

    #[test]
    fn losing_and_regaining_the_gear_shows_at_once() {
        let (mut app, mut r, mut fb) = tach_app();
        let mut shown = |app: &mut App, t, gear| {
            let rd = Readings { rpm: Some(2000.0), gear, ..Default::default() };
            app.frame(t, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
            app.readout_value
        };
        let g = |n| Some(ReadoutValue::Gear(Gear::Forward(n)));
        assert_eq!(shown(&mut app, 0, Some(Gear::Forward(3))), g(3));
        assert_eq!(shown(&mut app, 33, None), None);
        assert_eq!(shown(&mut app, 66, Some(Gear::Forward(4))), g(4));
        assert_eq!(shown(&mut app, 80, Some(Gear::Forward(5))), g(4)); // throttled
        assert_eq!(shown(&mut app, 166, Some(Gear::Forward(5))), g(5));
    }

    #[test]
    fn switching_to_the_tach_shows_the_gear_at_once() {
        let (mut app, mut r, mut fb) = setup(); // starts on oil temp
        let rd = Readings { oil_temp_f: Some(200.0), rpm: Some(2500.0), gear: Some(Gear::Forward(2)), ..Default::default() };
        app.frame(0, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        app.tap(1, 1, 10);
        app.frame(20, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        let (x, y) = app.menu_button(MenuItem::Gauge(GaugeKind::Tach)).expect("TACH in view");
        app.tap(x, y, 30);
        app.frame(40, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        assert_eq!(app.readout_value, Some(ReadoutValue::Gear(Gear::Forward(2))));
    }

    #[test]
    fn demo_steps_the_gear_with_the_sweep() {
        let (mut app, _, _) = tach_app();
        app.set_demo(true, 1_000);
        let rd = Readings { gear: Some(Gear::Reverse), ..Default::default() }; // ignored in demo
        let g = |n| Some(ReadoutValue::Gear(Gear::Forward(n)));
        assert_eq!(app.readout(1_000, &rd), g(1));
        assert_eq!(app.readout(8_500, &rd), g(4));
        assert_eq!(app.readout(16_000, &rd), g(6));
        assert_eq!(app.readout(23_500, &rd), g(4));
        assert_eq!(app.value(16_000, &rd), Some(8000.0));
    }

    #[test]
    fn boost_needs_both_pressures() {
        let rd = Readings { map_kpa: Some(170.45), baro_kpa: Some(101.5), ..Default::default() };
        assert!((rd.get(GaugeKind::Boost).unwrap() - 10.0).abs() < 0.01);
        // Key on, engine off: the manifold is at atmosphere.
        let rd = Readings { map_kpa: Some(101.5), baro_kpa: Some(101.5), ..Default::default() };
        assert_eq!(rd.get(GaugeKind::Boost), Some(0.0));
        assert_eq!(Readings { map_kpa: Some(170.0), ..Default::default() }.get(GaugeKind::Boost), None);
        assert_eq!(Readings { baro_kpa: Some(101.5), ..Default::default() }.get(GaugeKind::Boost), None);
    }
}
