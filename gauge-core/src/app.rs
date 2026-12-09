//! The app state machine: which gauge is showing, the menu's open pages, and
//! demo mode.
//!
//! The firmware calls [`App::press`], [`App::drag`], [`App::long_press`],
//! [`App::tap`] and [`App::release`] for each touch gesture and [`App::frame`] at a fixed rate
//! with the latest sensor readings. `frame` draws into the framebuffer and
//! returns the area that changed so the caller can flush just that.

use crate::can;
use crate::canvas::Canvas;
use crate::color::Color;
use crate::demo;
use crate::gauges::GaugeKind;
use crate::geom::{Rect, Rects, SCREEN};
use crate::menu::{self, Menu, MenuItem, Page};
use crate::render::{Renderer, View};

/// The readout changes at most this often, so the digits stay legible.
pub const READOUT_INTERVAL_MS: u64 = 100;
/// The menu closes itself after this long with no finger on the screen.
pub const MENU_TIMEOUT_MS: u64 = 8_000;
/// The most pages the menu has open at once, one over another.
const MAX_DEPTH: usize = 4;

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

/// The menu's open pages, each over the one before. Each keeps its own
/// scroll, so going back shows the page underneath as it was left.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stack {
    menus: [Menu; MAX_DEPTH],
    /// How many of `menus` are open; always at least one.
    depth: usize,
}

impl Stack {
    fn new(root: Menu) -> Self {
        Self { menus: [root; MAX_DEPTH], depth: 1 }
    }

    /// The page on screen.
    fn top(&self) -> Menu {
        self.menus[self.depth - 1]
    }

    fn top_mut(&mut self) -> &mut Menu {
        &mut self.menus[self.depth - 1]
    }

    /// Opens `m` over the page on screen. Past [`MAX_DEPTH`] it does nothing.
    fn push(&mut self, m: Menu) {
        debug_assert!(self.depth < MAX_DEPTH, "menu pages nested deeper than {MAX_DEPTH}");
        if self.depth < MAX_DEPTH {
            self.menus[self.depth] = m;
            self.depth += 1;
        }
    }

    /// Goes back to the page underneath. The first page stays.
    fn pop(&mut self) {
        self.depth = (self.depth - 1).max(1);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Screen {
    Gauge,
    Menu {
        stack: Stack,
        /// The page on screen, and the demo mode it was drawn with, once drawn.
        shown: Option<(Menu, bool)>,
        /// When the menu was opened or last touched.
        touched_ms: u64,
    },
}

pub struct App {
    gauge: GaugeKind,
    demo: bool,
    demo_start_ms: u64,
    screen: Screen,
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
    readout_value: Option<f32>,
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

    /// The menu page on screen, if the menu is open.
    pub fn menu_page(&self) -> Option<&'static Page> {
        match self.screen {
            Screen::Menu { stack, .. } => Some(stack.top().page()),
            Screen::Gauge => None,
        }
    }

    /// Where to tap for `item` on the open menu's page: the center of its
    /// option (or of the BACK header), if that is in view.
    pub fn menu_button(&self, item: MenuItem) -> Option<(i32, i32)> {
        match self.screen {
            Screen::Menu { stack, .. } => stack.top().button_center(item, self.demo),
            Screen::Gauge => None,
        }
    }

    /// Opens the menu on `page`, the first page it shows (with no BACK
    /// header). [`App::long_press`] opens it on [`menu::MAIN`].
    pub fn open_menu(&mut self, page: &'static Page, now_ms: u64) {
        let stack = Stack::new(Menu::root(page, self.gauge));
        self.screen = Screen::Menu { stack, shown: None, touched_ms: now_ms };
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

    /// Handles a finger held still for [`crate::touch::LONG_PRESS_MS`]: opens
    /// the menu. With the menu open, it only restarts its timeout.
    pub fn long_press(&mut self, now_ms: u64) {
        match self.screen {
            Screen::Gauge => self.open_menu(&menu::MAIN, now_ms),
            Screen::Menu { .. } => self.touch_menu(now_ms),
        }
    }

    /// Restarts the menu's timeout, if it is open.
    fn touch_menu(&mut self, now_ms: u64) {
        if let Screen::Menu { touched_ms, .. } = &mut self.screen {
            *touched_ms = now_ms;
        }
    }

    /// Handles a tap (which also ends the press). Returns the newly selected
    /// gauge when the selection changed, so the caller can persist it.
    ///
    /// On the menu: a gauge closes it, DEMO toggles and stays, an option that
    /// opens a page opens it over this one, BACK goes back to the page
    /// underneath, and anywhere else closes the menu.
    pub fn tap(&mut self, x: i32, y: i32, now_ms: u64) -> Option<GaugeKind> {
        self.pressed = false;
        let Screen::Menu { stack, .. } = &mut self.screen else {
            // A tap on the gauge is kept free for swapping to a second gauge.
            return None;
        };
        match stack.top().hit_test(x, y, self.demo) {
            Some(MenuItem::Gauge(kind)) => {
                self.close_menu();
                (kind != self.gauge).then(|| {
                    self.gauge = kind;
                    self.demo_start_ms = now_ms;
                    self.readout_updated_ms = None;
                    kind
                })
            }
            Some(MenuItem::Demo) => {
                self.set_demo(!self.demo, now_ms);
                self.touch_menu(now_ms);
                None
            }
            Some(MenuItem::Open(page)) => {
                stack.push(Menu::child(page, self.gauge));
                self.touch_menu(now_ms);
                None
            }
            Some(MenuItem::Back) => {
                stack.pop();
                self.touch_menu(now_ms);
                None
            }
            None => {
                self.close_menu();
                None
            }
        }
    }

    /// Handles a finger dragging `dy` pixels down (negative: up): scrolls the
    /// menu's page on screen, if it is open, and keeps it open.
    pub fn drag(&mut self, dy: i32, now_ms: u64) {
        if let Screen::Menu { stack, .. } = &mut self.screen {
            stack.top_mut().drag(dy);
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
        if let Screen::Menu { stack, shown, touched_ms } = self.screen {
            let menu = stack.top();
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
                Some((old, old_demo)) if old == menu && old_demo == self.demo => return Rects::EMPTY,
                Some((old, old_demo)) => {
                    // Scrolled, toggled or changed page: put back the dimmed
                    // gauge where the options were and now are, then draw
                    // them there anew.
                    let dirty = menu.changes(&old, old_demo, self.gauge, self.demo);
                    for &area in dirty.as_slice() {
                        cv.copy_rect_from(self.backdrop, area);
                    }
                    dirty
                }
            };
            menu.draw(cv, &mut self.labels, self.gauge, self.demo, dirty.as_slice());
            self.screen = Screen::Menu { stack, shown: Some((menu, self.demo)), touched_ms };
            return dirty;
        }
        Rects::from(self.draw_gauge(now_ms, readings, r, cv))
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

    // A root long enough to scroll, with a chain two pages deep opening from
    // its last row.
    static INNER: Page = Page { label: "INNER", rows: &[MenuItem::Demo] };
    static MIDDLE: Page = Page { label: "MIDDLE", rows: &[MenuItem::Open(&INNER)] };
    static ROOT: Page = Page {
        label: "ROOT",
        rows: &[
            MenuItem::Gauge(GaugeKind::Boost),
            MenuItem::Gauge(GaugeKind::Tach),
            MenuItem::Gauge(GaugeKind::Coolant),
            MenuItem::Gauge(GaugeKind::Boost),
            MenuItem::Gauge(GaugeKind::Tach),
            MenuItem::Gauge(GaugeKind::Coolant),
            MenuItem::Open(&MIDDLE),
        ],
    };

    /// Taps the middle of `item` on the open menu.
    fn tap_on(app: &mut App, item: MenuItem, t: u64) -> Option<GaugeKind> {
        let (x, y) = app.menu_button(item).unwrap_or_else(|| panic!("{item:?} not in view"));
        app.tap(x, y, t)
    }

    /// The open menu drawn in one go over its backdrop: what the screen must
    /// show, however it got there.
    fn drawn_from_scratch(app: &App) -> alloc::vec::Vec<Color> {
        let Screen::Menu { stack, .. } = app.screen else { panic!("menu closed") };
        let mut fb = app.backdrop.to_vec();
        stack.top().draw(&mut Canvas::new(&mut fb, WIDTH, HEIGHT), &mut menu::Labels::new(), app.gauge, app.demo, &[SCREEN]);
        fb
    }

    /// The first pixel where `a` and `b` differ.
    fn first_diff(a: &[Color], b: &[Color]) -> Option<(usize, usize)> {
        a.iter().zip(b).position(|(p, q)| p != q).map(|i| (i % WIDTH, i / WIDTH))
    }

    fn setup() -> (App, Renderer, alloc::vec::Vec<Color>) {
        let face = Box::leak(vec![0u16; WIDTH * HEIGHT].into_boxed_slice());
        let backdrop = Box::leak(vec![0u16; WIDTH * HEIGHT].into_boxed_slice());
        (App::new(GaugeKind::OilTemp, backdrop), Renderer::new(face), vec![0u16; WIDTH * HEIGHT])
    }

    #[test]
    fn long_press_opens_menu_and_buttons_act() {
        let (mut app, mut r, mut fb) = setup();
        let rd = Readings { oil_temp_f: Some(180.0), map_kpa: Some(122.0), baro_kpa: Some(101.3), rpm: Some(2500.0), coolant_f: Some(195.0) };
        let mut frame = |app: &mut App, t| app.frame(t, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT)).bounds();

        assert_eq!(frame(&mut app, 0), SCREEN);
        assert!(!app.menu_open());
        assert_eq!(app.menu_button(MenuItem::Demo), None);

        let cy = HEIGHT as i32 / 2;
        let button = |app: &App, item| app.menu_button(item).expect("option in view");

        // A long press opens the menu; the next frame draws it once.
        app.long_press(100);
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
        app.long_press(250);
        let tach = button(&app, MenuItem::Gauge(GaugeKind::Tach));
        assert_eq!(app.tap(tach.0, tach.1, 260), Some(GaugeKind::Tach));
        assert_eq!(app.value(270, &rd), Some(2500.0));
        // And COOLANT.
        app.long_press(272);
        let coolant = button(&app, MenuItem::Gauge(GaugeKind::Coolant));
        assert_eq!(app.tap(coolant.0, coolant.1, 274), Some(GaugeKind::Coolant));
        assert_eq!(app.value(276, &rd), Some(195.0));
        // Back to BOOST.
        app.long_press(280);
        let boost = button(&app, MenuItem::Gauge(GaugeKind::Boost));
        app.tap(boost.0, boost.1, 290);

        // Demo toggles on and off on Settings, which stays open, without
        // changing the gauge.
        app.long_press(300);
        let settings = button(&app, MenuItem::Open(&menu::SETTINGS));
        assert_eq!(app.tap(settings.0, settings.1, 305), None);
        let demo = button(&app, MenuItem::Demo);
        assert_eq!(app.tap(demo.0, demo.1, 310), None);
        assert!(app.demo());
        assert_eq!(app.tap(demo.0, demo.1, 410), None);
        assert!(!app.demo());
        assert!(app.menu_open());

        // Tapping outside the buttons just closes the menu.
        assert_eq!(app.tap(WIDTH as i32 * 15 / 16, cy, 510), None);
        assert!(!app.menu_open());
        assert_eq!(app.gauge(), GaugeKind::Boost);
    }

    #[test]
    fn a_tap_on_the_gauge_does_nothing() {
        let (mut app, mut r, mut fb) = setup();
        let rd = Readings::default();
        app.frame(0, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        assert_eq!(app.tap(WIDTH as i32 / 2, HEIGHT as i32 / 2, 10), None);
        assert!(!app.menu_open());
        assert_eq!(app.frame(20, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT)).bounds(), Rect::EMPTY);
    }

    #[test]
    fn lifting_after_the_long_press_selects_nothing() {
        let (mut app, mut r, mut fb) = setup();
        let rd = Readings::default();
        app.press(0);
        app.long_press(2_000);
        assert!(app.menu_open());
        app.frame(2_010, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        // The finger lifts where it held (a Release, not a Tap).
        app.release(2_500);
        assert!(app.menu_open());
        assert_eq!(app.gauge(), GaugeKind::OilTemp);
        assert!(!app.demo());
    }

    #[test]
    fn menu_times_out() {
        let (mut app, mut r, mut fb) = setup();
        let rd = Readings::default();
        app.long_press(1000);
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
        app.long_press(1000);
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
        app.long_press(1000);
        frame(&mut app, 1010);
        // A finger rests on the menu without moving, long past the timeout.
        app.press(2000);
        assert!(frame(&mut app, 2000 + 3 * MENU_TIMEOUT_MS));
        // The countdown starts again when it lifts.
        app.release(30_000);
        assert!(frame(&mut app, 30_000 + MENU_TIMEOUT_MS - 1));
        assert!(!frame(&mut app, 30_000 + MENU_TIMEOUT_MS));

        // A press alone also restarts it.
        app.long_press(50_000);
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
        static LONG: Page = Page {
            label: "LONG",
            rows: &[
                MenuItem::Gauge(GaugeKind::Boost),
                MenuItem::Gauge(GaugeKind::OilTemp),
                MenuItem::Gauge(GaugeKind::Tach),
                MenuItem::Demo,
                MenuItem::Gauge(GaugeKind::Boost),
                MenuItem::Gauge(GaugeKind::OilTemp),
                MenuItem::Gauge(GaugeKind::Tach),
            ],
        };
        let rd = Readings { oil_temp_f: Some(212.0), map_kpa: Some(34.0), baro_kpa: Some(101.6), rpm: Some(3000.0), coolant_f: Some(201.0) };
        let open = || {
            let (mut app, mut r, mut fb) = setup();
            app.frame(0, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
            app.open_menu(&LONG, 5);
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
        // The menu is drawn, then two gestures arrive before the next frame: a
        // gauge pick (closing the menu) and a long press opening it again.
        let (mut app, mut r, mut fb) = setup();
        app.frame(0, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        app.long_press(5);
        app.frame(10, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        tap_on(&mut app, MenuItem::Gauge(GaugeKind::Boost), 20);
        app.long_press(25);
        assert_eq!(app.frame(30, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT)).bounds(), SCREEN);

        // The screen matches the same menu opened from scratch.
        let (mut fresh, mut r2, mut fb2) = setup();
        fresh.long_press(15);
        tap_on(&mut fresh, MenuItem::Gauge(GaugeKind::Boost), 20);
        fresh.long_press(25);
        fresh.frame(30, &rd, &mut r2, &mut Canvas::new(&mut fb2, WIDTH, HEIGHT));
        let diff = fb.iter().zip(&fb2).position(|(a, b)| a != b);
        assert_eq!(diff.map(|i| (i % WIDTH, i / WIDTH)), None, "first differing pixel");
    }

    #[test]
    fn settings_holds_demo_and_back_returns() {
        let (mut app, _, _) = setup();
        app.long_press(0);
        assert_eq!(app.menu_page(), Some(&menu::MAIN));
        assert_eq!(tap_on(&mut app, MenuItem::Open(&menu::SETTINGS), 10), None);
        assert_eq!(app.menu_page(), Some(&menu::SETTINGS));
        // DEMO toggles and stays on Settings.
        tap_on(&mut app, MenuItem::Demo, 20);
        assert!(app.demo() && app.menu_page() == Some(&menu::SETTINGS));
        tap_on(&mut app, MenuItem::Demo, 30);
        assert!(!app.demo() && app.menu_page() == Some(&menu::SETTINGS));
        tap_on(&mut app, MenuItem::Back, 40);
        assert_eq!(app.menu_page(), Some(&menu::MAIN));
        assert_eq!(app.gauge(), GaugeKind::OilTemp);
    }

    #[test]
    fn back_returns_to_the_page_as_it_was() {
        let (mut app, _, _) = setup();
        app.open_menu(&ROOT, 0);
        app.drag(-10_000, 5);
        let before = app.menu_button(MenuItem::Open(&MIDDLE));
        tap_on(&mut app, MenuItem::Open(&MIDDLE), 10);
        tap_on(&mut app, MenuItem::Open(&INNER), 20);
        assert_eq!(app.menu_page(), Some(&INNER));
        tap_on(&mut app, MenuItem::Back, 30);
        assert_eq!(app.menu_page(), Some(&MIDDLE));
        tap_on(&mut app, MenuItem::Back, 40);
        assert_eq!(app.menu_page(), Some(&ROOT));
        assert_eq!(app.menu_button(MenuItem::Open(&MIDDLE)), before);
    }

    #[test]
    fn scrolled_page_changes_redraw_exactly() {
        // Scrolling, pushing and popping over a scrolled page, and a DEMO
        // toggle on top, a frame after each: the screen is always what
        // drawing the page on top in one go gives.
        let rd = Readings { oil_temp_f: Some(212.0), ..Default::default() };
        let (mut app, mut r, mut fb) = setup();
        app.frame(0, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        app.open_menu(&ROOT, 5);
        app.frame(10, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        let mut t = 10;
        let mut check = |app: &mut App, what: &str| {
            t += 10;
            app.frame(t, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
            assert_eq!(first_diff(&fb, &drawn_from_scratch(app)), None, "after {what}");
        };
        app.drag(-37, 15);
        check(&mut app, "a short scroll");
        app.drag(-10_000, 15);
        check(&mut app, "scrolling to the end");
        for item in [MenuItem::Open(&MIDDLE), MenuItem::Open(&INNER), MenuItem::Demo, MenuItem::Back, MenuItem::Back] {
            tap_on(&mut app, item, 20);
            check(&mut app, &alloc::format!("{item:?}"));
        }
        assert_eq!(app.menu_page(), Some(&ROOT));
        app.drag(52, 30);
        check(&mut app, "scrolling back up");
    }

    #[test]
    fn leaving_from_settings_closes_everything() {
        let (mut app, mut r, mut fb) = setup();
        let rd = Readings::default();
        // Tapping off the options.
        app.long_press(0);
        tap_on(&mut app, MenuItem::Open(&menu::SETTINGS), 10);
        assert_eq!(app.tap(WIDTH as i32 * 15 / 16, HEIGHT as i32 / 2, 20), None);
        assert!(!app.menu_open());
        app.long_press(30);
        assert_eq!(app.menu_page(), Some(&menu::MAIN));
        // The timeout.
        tap_on(&mut app, MenuItem::Open(&menu::SETTINGS), 40);
        app.frame(50, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        app.frame(40 + MENU_TIMEOUT_MS, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        assert!(!app.menu_open());
        app.long_press(20_000);
        assert_eq!(app.menu_page(), Some(&menu::MAIN));
    }

    #[test]
    fn long_press_with_the_menu_open_keeps_the_page() {
        let (mut app, _, _) = setup();
        app.long_press(0);
        tap_on(&mut app, MenuItem::Open(&menu::SETTINGS), 10);
        app.long_press(5_000);
        assert_eq!(app.menu_page(), Some(&menu::SETTINGS));
    }

    #[test]
    fn toggling_demo_redraws_exactly() {
        let rd = Readings { oil_temp_f: Some(212.0), ..Default::default() };
        let (mut app, mut r, mut fb) = setup();
        app.frame(0, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        app.long_press(5);
        tap_on(&mut app, MenuItem::Open(&menu::SETTINGS), 6);
        app.frame(10, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        // DEMO on, off and on, a frame after each: only the row is redrawn,
        // and the screen is what drawing the page in one go gives.
        for t in [20, 40, 60] {
            tap_on(&mut app, MenuItem::Demo, t);
            let dirty = app.frame(t + 10, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
            assert_ne!(dirty.bounds(), SCREEN, "a toggle redraws only the row");
            assert_eq!(first_diff(&fb, &drawn_from_scratch(&app)), None, "after the toggle at {t}");
        }
    }

    #[test]
    fn page_changes_redraw_exactly() {
        let rd = Readings { oil_temp_f: Some(212.0), ..Default::default() };
        let settings = MenuItem::Open(&menu::SETTINGS);
        let (mut app, mut r, mut fb) = setup();
        app.frame(0, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        app.long_press(5);
        app.frame(10, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        // One change a frame: into Settings, back, and in again.
        for (t, item) in [(20, settings), (40, MenuItem::Back), (60, settings)] {
            tap_on(&mut app, item, t);
            let dirty = app.frame(t + 10, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
            assert_ne!(dirty.bounds(), SCREEN, "a page change redraws only what moved");
            assert_eq!(first_diff(&fb, &drawn_from_scratch(&app)), None, "after {item:?} at {t}");
        }
        // Several changes before one frame: ending on Settings, then on main.
        let batches: [(u64, &[MenuItem], &Page); 2] = [
            (80, &[MenuItem::Demo, MenuItem::Back, settings], &menu::SETTINGS),
            (100, &[MenuItem::Demo, MenuItem::Back], &menu::MAIN),
        ];
        for (t, taps, page) in batches {
            for (i, &item) in taps.iter().enumerate() {
                tap_on(&mut app, item, t + i as u64);
            }
            app.frame(t + 10, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
            assert_eq!(app.menu_page(), Some(page));
            assert_eq!(first_diff(&fb, &drawn_from_scratch(&app)), None, "after the taps at {t}");
        }
    }

    #[test]
    fn demo_sweeps_from_turn_on_time() {
        let (mut app, _, _) = setup();
        app.long_press(5_000);
        tap_on(&mut app, MenuItem::Open(&menu::SETTINGS), 5_000);
        tap_on(&mut app, MenuItem::Demo, 5_000);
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
