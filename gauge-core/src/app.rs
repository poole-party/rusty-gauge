//! The app state machine: the active and hot swap gauges, the menu's open
//! pages, and demo mode.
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
use crate::geom::{Rects, SCREEN};
use crate::menu::{self, Header, Menu, MenuItem, Page, State, Target};
use crate::mixture::{LeanWarning, demo_warning};
use crate::render::{Renderer, View};
use crate::saved::Setting;
use crate::shift::{DIM, DOTS, ShiftLight, ShiftShow};

/// The readout changes at most this often, so the digits stay legible.
pub const READOUT_INTERVAL_MS: u64 = 100;
/// The menu closes itself after this long with no finger on the screen,
/// saving nothing.
pub const MENU_TIMEOUT_MS: u64 = 15_000;
/// Two taps on the gauge this close together (between the lifts) swap it for
/// the hot swap gauge, or back.
pub const DOUBLE_TAP_MS: u64 = 500;
/// The most pages the menu has open at once, one over another: the main page
/// and a gauge page.
const MAX_DEPTH: usize = 2;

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
    pub intake_f: Option<f32>,
    /// Air-fuel ratio from the hub, gasoline-equivalent.
    pub afr: Option<f32>,
}

impl Readings {
    pub fn get(&self, kind: GaugeKind) -> Option<f32> {
        match kind {
            GaugeKind::OilTemp => self.oil_temp_f,
            GaugeKind::Boost => self.boost_psi(),
            GaugeKind::Tach => self.rpm,
            GaugeKind::Coolant => self.coolant_f,
            GaugeKind::IntakeTemp => self.intake_f,
            GaugeKind::Mixture => self.afr,
        }
    }

    /// Boost in psi: manifold pressure less barometric pressure. Without both
    /// there is no reading.
    pub fn boost_psi(&self) -> Option<f32> {
        Some(can::boost_psi(self.map_kpa?, self.baro_kpa?))
    }
}

/// The menu's open pages, each over the one before. Each keeps its own
/// scroll, so going back shows the page underneath as it was left, but with
/// its value starting over.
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
        self.top_mut().restart_value();
    }
}

// There's one Screen, in App, and the frame loop copies it: boxing the menu
// to shrink it would cost that copy and a heap allocation for nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug, PartialEq)]
enum Screen {
    Gauge,
    Menu {
        stack: Stack,
        /// The page on screen, and the state it was drawn in, once drawn.
        shown: Option<(Menu, State)>,
        /// When the menu was opened or last touched.
        touched_ms: u64,
    },
}

pub struct App {
    /// The gauge chosen with SELECT on the menu's ACTIVE page, shown at
    /// power-up.
    active: GaugeKind,
    /// The gauge chosen with SELECT on the menu's HOT SWAP page, if any.
    hot_swap: Option<GaugeKind>,
    /// Which gauges show the shift light, as SHIFT SHOW on the menu has it.
    shift_show: ShiftShow,
    /// The shift dots' countdown, zone and flash, from the RPM every frame.
    shift: ShiftLight,
    /// The hot swap gauge is on screen rather than the active one. Only ever
    /// set while there is a hot swap gauge other than the active one.
    showing_hot_swap: bool,
    /// When the last tap on the gauge landed, while a second one within
    /// [`DOUBLE_TAP_MS`] would make a double tap.
    last_tap_ms: Option<u64>,
    demo: bool,
    demo_start_ms: u64,
    /// The mixture gauge's lean-under-boost warning, with its hold.
    lean: LeanWarning,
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
    /// Starts on the `active` gauge, with `hot_swap` and `shift_show` chosen
    /// and demo mode off. `backdrop` must hold `WIDTH * HEIGHT` pixels; on the
    /// device it lives in PSRAM.
    pub fn new(active: GaugeKind, hot_swap: Option<GaugeKind>, shift_show: ShiftShow, backdrop: &'static mut [Color]) -> Self {
        assert_eq!(backdrop.len(), crate::WIDTH * crate::HEIGHT, "backdrop size");
        Self {
            active,
            hot_swap,
            shift_show,
            shift: ShiftLight::default(),
            showing_hot_swap: false,
            last_tap_ms: None,
            demo: false,
            demo_start_ms: 0,
            lean: LeanWarning::default(),
            screen: Screen::Gauge,
            backdrop,
            labels: menu::Labels::new(),
            menu_drawn: false,
            pressed: false,
            readout_value: None,
            readout_updated_ms: None,
        }
    }

    /// The gauge on screen: the active one, or the hot swap one after a
    /// double tap.
    pub fn gauge(&self) -> GaugeKind {
        match (self.showing_hot_swap, self.hot_swap) {
            (true, Some(kind)) => kind,
            _ => self.active,
        }
    }

    /// The gauge chosen with SELECT on the menu's ACTIVE page, shown at
    /// power-up.
    pub fn active(&self) -> GaugeKind {
        self.active
    }

    /// The gauge a double tap swaps to, if one is chosen.
    pub fn hot_swap(&self) -> Option<GaugeKind> {
        self.hot_swap
    }

    /// Whether the display should be asking the hub for the mixture: its gauge
    /// is on screen (the menu over it counts) and not the demo sweep.
    pub fn wants_mixture(&self) -> bool {
        self.gauge() == GaugeKind::Mixture && !self.demo
    }

    /// Which gauges show the shift light.
    pub fn shift_show(&self) -> ShiftShow {
        self.shift_show
    }

    pub fn demo(&self) -> bool {
        self.demo
    }

    /// SHIFT SHOW puts the shift dots on the gauge on screen.
    fn dots_shown(&self) -> bool {
        self.shift_show.shows_on(self.gauge())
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

    /// Where to tap for `target` on the open menu's page, if it is on screen.
    pub fn menu_button(&self, target: Target) -> Option<(i32, i32)> {
        match self.screen {
            Screen::Menu { stack, .. } => stack.top().button_center(target, &self.menu_state()),
            Screen::Gauge => None,
        }
    }

    /// The option sitting still in the open menu's selector, if one is.
    pub fn menu_selected(&self) -> Option<MenuItem> {
        match self.screen {
            Screen::Menu { stack, .. } => stack.top().settled(),
            Screen::Gauge => None,
        }
    }

    /// Opens the menu on `page`, the first page it shows (under EXIT).
    /// [`App::long_press`] opens it on [`menu::MAIN`].
    pub fn open_menu(&mut self, page: &'static Page, now_ms: u64) {
        let stack = Stack::new(Menu::root(page, &self.menu_state()));
        self.screen = Screen::Menu { stack, shown: None, touched_ms: now_ms };
    }

    /// The settings the menu shows as its main page's values, and opens the
    /// gauge pages on.
    fn menu_state(&self) -> State {
        State { active: self.active, hot_swap: self.hot_swap, demo: self.demo, shift_show: self.shift_show }
    }

    /// Handles a finger touching down.
    pub fn press(&mut self, now_ms: u64) {
        self.pressed = true;
        self.touch_menu(now_ms);
    }

    /// Handles a finger lifting after anything but a tap. If it was dragging
    /// the menu, the option nearest the selector slides into it.
    pub fn release(&mut self, now_ms: u64) {
        self.pressed = false;
        self.last_tap_ms = None;
        if let Screen::Menu { stack, .. } = &mut self.screen {
            stack.top_mut().release(now_ms);
        }
        self.touch_menu(now_ms);
    }

    /// Handles a finger held still for [`crate::touch::LONG_PRESS_MS`]: opens
    /// the menu. With the menu open, it only restarts its timeout.
    pub fn long_press(&mut self, now_ms: u64) {
        self.last_tap_ms = None;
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

    /// Handles a tap (which also ends the press). Returns the setting that
    /// changed, if one did, so the caller can persist it.
    ///
    /// On the gauge: a second tap within [`DOUBLE_TAP_MS`] of the first swaps
    /// between the active and hot swap gauge, if there is a hot swap gauge
    /// other than the active one. Swapping saves nothing.
    ///
    /// On the menu: EXIT closes it and BACK goes back to the page underneath.
    /// Another option's row slides it into the selector. The value beside the
    /// selector acts on the option settled there: ACTIVE or HOT SWAP opens
    /// its gauge page, SHIFT SHOW steps to its next choice (and saves it),
    /// DEMO turns demo mode on or off, and SELECT makes the choice that gauge
    /// and goes back. Anywhere else does nothing.
    pub fn tap(&mut self, x: i32, y: i32, now_ms: u64) -> Option<Setting> {
        self.pressed = false;
        let (gauge, dots) = (self.gauge(), self.dots_shown());
        let changed = self.act_on_tap(x, y, now_ms);
        if self.gauge() != gauge {
            // A new gauge's demo sweep starts from the bottom, and its
            // readout shows at once.
            self.demo_start_ms = now_ms;
            self.readout_updated_ms = None;
        }
        // Behind a menu that stays open, a new gauge, or SHIFT SHOW putting
        // the dots on the gauge or taking them off, shows dimmed at once.
        if (self.gauge() != gauge || self.dots_shown() != dots)
            && let Screen::Menu { shown, .. } = &mut self.screen
        {
            *shown = None;
        }
        changed
    }

    fn act_on_tap(&mut self, x: i32, y: i32, now_ms: u64) -> Option<Setting> {
        let state = self.menu_state();
        let Screen::Menu { stack, .. } = &mut self.screen else {
            match self.last_tap_ms.take() {
                Some(t) if now_ms.saturating_sub(t) <= DOUBLE_TAP_MS => {
                    if self.hot_swap.is_some_and(|k| k != self.active) {
                        self.showing_hot_swap = !self.showing_hot_swap;
                    }
                }
                _ => self.last_tap_ms = Some(now_ms),
            }
            return None;
        };
        let menu = stack.top_mut();
        let changed = match menu.hit_test(x, y) {
            Some(Target::Header) => match menu.header() {
                Header::Exit => {
                    self.close_menu();
                    return None;
                }
                Header::Back => {
                    stack.pop();
                    None
                }
            },
            Some(Target::Row(i)) => {
                menu.slide_to(i, now_ms);
                None
            }
            Some(Target::Value) => match menu.settled() {
                Some(MenuItem::Active) => {
                    stack.push(Menu::child(&menu::ACTIVE_GAUGES, &state));
                    None
                }
                Some(MenuItem::HotSwap) => {
                    stack.push(Menu::child(&menu::HOT_SWAP_GAUGES, &state));
                    None
                }
                Some(MenuItem::ShiftShow) => {
                    self.shift_show = self.shift_show.next();
                    Some(Setting::ShiftShow(self.shift_show))
                }
                Some(MenuItem::Demo) => {
                    self.set_demo(!self.demo, now_ms);
                    None
                }
                Some(MenuItem::PickActive(kind)) => {
                    stack.pop();
                    self.showing_hot_swap = false;
                    (kind != self.active).then(|| {
                        self.active = kind;
                        Setting::Active(kind)
                    })
                }
                Some(MenuItem::PickHotSwap(kind)) => {
                    stack.pop();
                    // While it shows, a new choice shows at once; none, or the
                    // active gauge, goes back to the active gauge.
                    if kind.is_none_or(|k| k == self.active) {
                        self.showing_hot_swap = false;
                    }
                    (kind != self.hot_swap).then(|| {
                        self.hot_swap = kind;
                        Setting::HotSwap(kind)
                    })
                }
                None => None,
            },
            None => None,
        };
        self.touch_menu(now_ms);
        changed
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
            let spec = self.gauge().spec();
            Some(demo::sweep(now_ms.saturating_sub(self.demo_start_ms), spec.min(), spec.max()))
        } else {
            readings.get(self.gauge())
        }
    }

    /// Advances one frame and draws it. Returns the area of `cv` that changed.
    pub fn frame(&mut self, now_ms: u64, readings: &Readings, r: &mut Renderer, cv: &mut Canvas) -> Rects {
        // On the tach the shift dots follow what it shows, demo sweep
        // included; on the other gauges they follow the engine.
        let rpm = if self.gauge() == GaugeKind::Tach { self.value(now_ms, readings) } else { readings.rpm };
        self.shift.update(rpm, now_ms);
        let state = self.menu_state();
        if let Screen::Menu { stack, .. } = &mut self.screen {
            stack.top_mut().tick(now_ms, &state);
        }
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
                    // to date first. Keep the dimmed gauge, with the
                    // header's line over it, for scrolling.
                    self.draw_gauge(now_ms, readings, r, cv);
                    menu::draw_backdrop(cv);
                    self.backdrop.copy_from_slice(cv.pixels());
                    self.menu_drawn = true;
                    Rects::from(SCREEN)
                }
                Some((old, old_state)) if old == menu && old_state == state => return Rects::EMPTY,
                Some((old, old_state)) => {
                    // Scrolled, toggled or changed page: put back the
                    // backdrop where the options and value were and now
                    // are, and the selector if its length changed, then
                    // draw them there anew.
                    let dirty = menu.changes(&old, &old_state, &state);
                    for &area in dirty.as_slice() {
                        cv.copy_rect_from(self.backdrop, area);
                    }
                    dirty
                }
            };
            menu.draw(cv, &mut self.labels, &state, dirty.as_slice());
            self.screen = Screen::Menu { stack, shown: Some((menu, state)), touched_ms };
            return dirty;
        }
        self.draw_gauge(now_ms, readings, r, cv)
    }

    fn draw_gauge(&mut self, now_ms: u64, readings: &Readings, r: &mut Renderer, cv: &mut Canvas) -> Rects {
        let spec = self.gauge().spec();
        let value = self.value(now_ms, readings);
        let due = self.readout_updated_ms.is_none_or(|t| now_ms.saturating_sub(t) >= READOUT_INTERVAL_MS);
        // A fault shows immediately rather than waiting for the next readout tick.
        if due || value.is_none() != self.readout_value.is_none() {
            self.readout_value = value;
            self.readout_updated_ms = Some(now_ms);
        }
        // Dim under the menu: its backdrop doesn't count down or flash.
        let dots = self.dots_shown().then(|| if self.menu_open() { [DIM; DOTS] } else { self.shift.dots(now_ms) });
        let warning = self.gauge() == GaugeKind::Mixture
            && if self.demo { demo_warning(now_ms.saturating_sub(self.demo_start_ms)) } else { self.lean.update(readings.afr, readings.boost_psi(), now_ms) };
        r.draw(cv, spec, View::new(spec, value, self.readout_value, self.demo).with_dots(dots).with_warning(warning))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{self, Color};
    use crate::geom::Rect;
    use crate::menu::SLIDE_MS;
    use crate::saved::Setting;
    // Explicit, over the glob imports: `MenuItem::ShiftShow` shares the name.
    use crate::render::{dots_at, segment_at};
    use crate::shift::{FLASH_HALF_MS, ShiftShow};
    use crate::{HEIGHT, WIDTH};
    use GaugeKind::*;
    use MenuItem::*;
    use alloc::boxed::Box;
    use alloc::vec;
    use alloc::vec::Vec;

    fn leak_pixels() -> &'static mut [Color] {
        Box::leak(vec![0u16; WIDTH * HEIGHT].into_boxed_slice())
    }

    fn setup() -> (App, Renderer, Vec<Color>) {
        setup_with(OilTemp, None)
    }

    fn setup_with(active: GaugeKind, hot_swap: Option<GaugeKind>) -> (App, Renderer, Vec<Color>) {
        (App::new(active, hot_swap, ShiftShow::default(), leak_pixels()), Renderer::new(leak_pixels(), leak_pixels()), vec![0u16; WIDTH * HEIGHT])
    }

    /// A tap in the middle of the gauge.
    fn tap_gauge(app: &mut App, t: u64) -> Option<Setting> {
        app.tap(WIDTH as i32 / 2, HEIGHT as i32 / 2, t)
    }

    #[test]
    fn the_warning_shows_on_the_mixture_gauge_only() {
        let mut rig = Rig::new(Mixture, None);
        rig.rd = Readings { afr: Some(12.8), map_kpa: Some(136.1), baro_kpa: Some(101.6), ..rig.rd }; // 5 psi
        rig.frame();
        assert_eq!(segment_at(&rig.fb, 0), color::RED);
        assert_eq!(segment_at(&rig.fb, 8), color::GREEN);
        let mut rig = Rig::new(Boost, None);
        rig.rd = Readings { afr: Some(12.8), map_kpa: Some(136.1), baro_kpa: Some(101.6), ..rig.rd };
        rig.frame();
        assert_ne!(segment_at(&rig.fb, 0), color::RED);
    }

    #[test]
    fn the_demo_shows_the_warning_at_the_lean_end() {
        let mut rig = Rig::new(Mixture, None);
        rig.app.set_demo(true, 0);
        rig.frame_at(15_000);
        assert_eq!(segment_at(&rig.fb, 0), color::RED);
        assert_eq!(segment_at(&rig.fb, 29), color::GOLD); // the marker at 20
        rig.frame_at(20_000);
        assert_ne!(segment_at(&rig.fb, 0), color::RED);
    }

    #[test]
    fn wants_mixture_only_for_the_live_mixture_gauge() {
        let mut rig = Rig::new(Mixture, Some(Boost));
        assert!(rig.app.wants_mixture());
        rig.open(); // the menu over it still counts
        assert!(rig.app.wants_mixture());
        rig.app.set_demo(true, rig.t);
        assert!(!rig.app.wants_mixture());
        let mut rig = Rig::new(Boost, Some(Mixture));
        assert!(!rig.app.wants_mixture());
        tap_gauge(&mut rig.app, 1_000);
        tap_gauge(&mut rig.app, 1_100); // the double tap swaps to the mixture gauge
        assert!(rig.app.wants_mixture());
    }

    /// The first pixel where `a` and `b` differ.
    fn first_diff(a: &[Color], b: &[Color]) -> Option<(usize, usize)> {
        a.iter().zip(b).position(|(p, q)| p != q).map(|i| (i % WIDTH, i / WIDTH))
    }

    /// An app drawing into a framebuffer, with a clock each step moves on.
    struct Rig {
        app: App,
        r: Renderer,
        fb: Vec<Color>,
        rd: Readings,
        t: u64,
    }

    impl Rig {
        fn new(active: GaugeKind, hot_swap: Option<GaugeKind>) -> Self {
            let (app, r, fb) = setup_with(active, hot_swap);
            let rd = Readings { oil_temp_f: Some(212.0), map_kpa: Some(34.0), baro_kpa: Some(101.6), rpm: Some(3000.0), coolant_f: Some(197.0), intake_f: Some(97.0), afr: Some(14.7) };
            Rig { app, r, fb, rd, t: 0 }
        }

        fn with_shift_show(active: GaugeKind, shift_show: ShiftShow) -> Self {
            Rig { app: App::new(active, None, shift_show, leak_pixels()), ..Self::new(active, None) }
        }

        /// What the screen shows at each shift dot's center, left to right:
        /// black where there are none.
        fn dots(&self) -> [Color; DOTS] {
            dots_at(&self.fb)
        }

        /// What the menu's (dimmed) backdrop shows at each shift dot's center.
        fn backdrop_dots(&self) -> [Color; DOTS] {
            dots_at(self.app.backdrop)
        }

        /// Moves the clock on and draws a frame. Returns what changed.
        fn frame(&mut self) -> Rects {
            self.t += 10;
            self.app.frame(self.t, &self.rd, &mut self.r, &mut Canvas::new(&mut self.fb, WIDTH, HEIGHT))
        }

        /// Moves the clock to `t` and draws a frame.
        fn frame_at(&mut self, t: u64) -> Rects {
            self.t = t - 10;
            self.frame()
        }

        /// Draws the gauge, then opens the menu with a long press and draws it.
        fn open(&mut self) {
            self.frame();
            self.t += 10;
            self.app.long_press(self.t);
            self.frame();
        }

        /// Lets a slide finish, drawing a frame at its end.
        fn settle(&mut self) -> Rects {
            self.t += SLIDE_MS;
            self.frame()
        }

        fn tap_at(&mut self, x: i32, y: i32) -> Option<Setting> {
            self.t += 10;
            self.app.tap(x, y, self.t)
        }

        /// Taps `target` on the open menu.
        fn tap(&mut self, target: Target) -> Option<Setting> {
            let (x, y) = self.app.menu_button(target).unwrap_or_else(|| panic!("{target:?} not on screen"));
            self.tap_at(x, y)
        }

        fn drag(&mut self, dy: i32) {
            self.t += 10;
            self.app.drag(dy, self.t);
        }

        fn release(&mut self) {
            self.t += 10;
            self.app.release(self.t);
        }

        /// The open menu's page on screen.
        fn menu(&self) -> Menu {
            let Screen::Menu { stack, .. } = self.app.screen else { panic!("menu closed") };
            stack.top()
        }

        /// Brings `item` into the selector one row at a time, tapping the
        /// next row its way and letting each slide finish.
        fn bring(&mut self, item: MenuItem) {
            let to = self.menu().page().row(item).unwrap_or_else(|| panic!("{item:?} not on {:?}", self.menu().page()));
            while self.menu().selected() != to {
                let sel = self.menu().selected();
                self.tap(Target::Row(if to > sel { sel + 1 } else { sel - 1 }));
                self.settle();
            }
            assert_eq!(self.app.menu_selected(), Some(item));
        }

        /// Chooses `choice` as the hot swap gauge through the menu, then exits.
        fn choose_hot_swap(&mut self, choice: Option<GaugeKind>) -> Option<Setting> {
            self.open();
            self.bring(HotSwap);
            self.tap(Target::Value);
            self.bring(PickHotSwap(choice));
            let saved = self.tap(Target::Value);
            self.tap(Target::Header);
            assert!(!self.app.menu_open());
            self.frame();
            saved
        }

        /// The open menu drawn in one go over its backdrop: what the screen
        /// must show, however it got there.
        fn drawn_from_scratch(&self) -> Vec<Color> {
            let mut fb = self.app.backdrop.to_vec();
            self.menu().draw(&mut Canvas::new(&mut fb, WIDTH, HEIGHT), &mut menu::Labels::new(), &self.app.menu_state(), &[SCREEN]);
            fb
        }

        /// Draws a frame and checks the screen is what drawing the menu in one
        /// go gives. Returns what the frame changed.
        fn frame_exact(&mut self, after: &str) -> Rects {
            let dirty = self.frame();
            assert_eq!(first_diff(&self.fb, &self.drawn_from_scratch()), None, "after {after}");
            dirty
        }
    }

    #[test]
    fn long_press_opens_the_main_menu_on_active() {
        let mut rig = Rig::new(OilTemp, None);
        assert_eq!(rig.frame().bounds(), SCREEN);
        assert!(!rig.app.menu_open());
        assert_eq!(rig.app.menu_button(Target::Value), None);
        // A long press opens the menu; the next frame draws it once.
        rig.app.long_press(100);
        assert_eq!(rig.frame().bounds(), SCREEN);
        assert_eq!(rig.frame().bounds(), Rect::EMPTY);
        assert_eq!(rig.app.menu_page(), Some(&menu::MAIN));
        assert_eq!(rig.app.menu_selected(), Some(Active));
        assert!(rig.app.menu_button(Target::Value).is_some());
    }

    #[test]
    fn select_sets_the_active_gauge_and_goes_back() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open();
        // ACTIVE's value opens the gauge page on the active gauge.
        assert_eq!(rig.tap(Target::Value), None);
        assert_eq!(rig.app.menu_page(), Some(&menu::ACTIVE_GAUGES));
        assert_eq!(rig.app.menu_selected(), Some(PickActive(OilTemp)));
        rig.frame();
        // Sliding to BOOST changes nothing yet.
        rig.bring(PickActive(Boost));
        assert_eq!((rig.app.active(), rig.app.gauge()), (OilTemp, OilTemp));
        // SELECT saves it, shows it behind the menu and goes back.
        assert_eq!(rig.tap(Target::Value), Some(Setting::Active(Boost)));
        assert_eq!((rig.app.active(), rig.app.gauge()), (Boost, Boost));
        assert_eq!(rig.app.menu_page(), Some(&menu::MAIN));
        assert_eq!(rig.app.menu_selected(), Some(Active));
        assert_eq!(rig.frame().bounds(), SCREEN, "the backdrop is redrawn");
        assert_eq!(rig.frame().bounds(), Rect::EMPTY);
        // The same gauge again saves nothing, but still goes back.
        rig.tap(Target::Value);
        assert_eq!(rig.app.menu_selected(), Some(PickActive(Boost)));
        assert_eq!(rig.tap(Target::Value), None);
        assert_eq!(rig.app.menu_page(), Some(&menu::MAIN));
    }

    #[test]
    fn select_redraws_the_gauge_behind_the_menu() {
        // After picking BOOST, the screen is the menu opened over BOOST.
        let mut rig = Rig::new(OilTemp, None);
        rig.open();
        rig.tap(Target::Value);
        rig.bring(PickActive(Boost));
        rig.tap(Target::Value);
        rig.frame();
        let mut fresh = Rig::new(Boost, None);
        fresh.open();
        fresh.t = rig.t - 10;
        fresh.frame();
        assert_eq!(first_diff(&rig.fb, &fresh.fb), None);
    }

    #[test]
    fn back_and_the_timeout_leave_without_saving() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open();
        rig.tap(Target::Value);
        rig.bring(PickActive(Coolant));
        assert_eq!(rig.tap(Target::Header), None);
        assert_eq!(rig.app.menu_page(), Some(&menu::MAIN));
        assert_eq!(rig.app.active(), OilTemp);
        // The page opens on the active gauge again, not on the one left in
        // the selector.
        rig.tap(Target::Value);
        assert_eq!(rig.app.menu_selected(), Some(PickActive(OilTemp)));
        // The timeout closes everything.
        rig.bring(PickActive(Tach));
        rig.t += MENU_TIMEOUT_MS;
        rig.frame();
        assert!(!rig.app.menu_open());
        assert_eq!((rig.app.active(), rig.app.gauge()), (OilTemp, OilTemp));
        rig.app.long_press(rig.t);
        assert_eq!(rig.app.menu_page(), Some(&menu::MAIN));
    }

    #[test]
    fn exit_closes_the_menu() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open();
        rig.bring(Demo);
        assert_eq!(rig.tap(Target::Header), None);
        assert!(!rig.app.menu_open());
        assert_eq!(rig.frame().bounds(), SCREEN);
        // A tap anywhere above the list counts.
        rig.open();
        rig.tap_at(crate::px_i(150.0), crate::px_i(30.0));
        assert!(!rig.app.menu_open());
    }

    #[test]
    fn taps_on_empty_space_do_nothing() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open();
        // Below the last option, and on the selector itself.
        let (_, value_y) = rig.app.menu_button(Target::Value).unwrap();
        for (x, y) in [(WIDTH as i32 / 2, HEIGHT as i32 - crate::px_i(30.0)), (crate::px_i(60.0), value_y)] {
            assert_eq!(rig.tap_at(x, y), None);
            assert!(rig.app.menu_open(), "({x}, {y})");
            assert_eq!(rig.app.menu_selected(), Some(Active));
            assert_eq!(rig.frame().bounds(), Rect::EMPTY, "({x}, {y})");
        }
    }

    #[test]
    fn tapping_a_row_slides_it_into_the_selector() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open();
        let value = rig.app.menu_button(Target::Value).unwrap();
        rig.tap(Target::Row(2));
        // On its way, with no value showing, a tap where the value was does
        // nothing: it doesn't act, nor turn the list back.
        assert_eq!(rig.app.menu_selected(), None);
        rig.frame_exact("the first frame of the slide");
        assert_eq!(rig.app.menu_button(Target::Value), None);
        assert_eq!(rig.tap_at(value.0, value.1), None);
        assert_eq!(rig.app.shift_show(), ShiftShow::TachOnly);
        // It arrives after SLIDE_MS, its value showing, every frame drawn exactly.
        for _ in 0..(SLIDE_MS / 10) {
            rig.frame_exact("a frame of the slide");
        }
        assert_eq!(rig.app.menu_selected(), Some(MenuItem::ShiftShow));
        assert!(rig.app.menu_button(Target::Value).is_some());
    }

    #[test]
    fn lifting_after_a_drag_snaps_to_the_nearest_option() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open();
        // Past halfway to HOT SWAP...
        rig.app.press(rig.t);
        rig.drag(-crate::px_i(50.0));
        rig.frame();
        assert_eq!(rig.app.menu_selected(), None);
        rig.release();
        rig.settle();
        assert_eq!(rig.app.menu_selected(), Some(HotSwap));
        // ...and not quite halfway on to DEMO.
        rig.app.press(rig.t);
        rig.drag(-crate::px_i(20.0));
        rig.release();
        rig.settle();
        assert_eq!(rig.app.menu_selected(), Some(HotSwap));
    }

    #[test]
    fn a_single_tap_on_the_gauge_does_nothing() {
        let (mut app, mut r, mut fb) = setup_with(OilTemp, Some(Coolant));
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
        assert_eq!(app.menu_selected(), Some(Active));
        assert_eq!(app.gauge(), OilTemp);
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
        assert_eq!(MENU_TIMEOUT_MS, 15_000);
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
        app.release(60_000);
        assert!(frame(&mut app, 60_000 + MENU_TIMEOUT_MS - 1));
        assert!(!frame(&mut app, 60_000 + MENU_TIMEOUT_MS));

        // A press alone also restarts it.
        app.long_press(100_000);
        app.press(105_000);
        app.release(105_100);
        assert!(frame(&mut app, 100_000 + MENU_TIMEOUT_MS));
        assert!(!frame(&mut app, 105_100 + MENU_TIMEOUT_MS));
    }

    #[test]
    fn dragging_the_gauge_does_nothing() {
        let (mut app, mut r, mut fb) = setup();
        let rd = Readings::default();
        app.frame(0, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        app.drag(-40, 10);
        app.release(15);
        assert!(!app.menu_open());
        assert_eq!(app.frame(20, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT)).bounds(), Rect::EMPTY);
    }

    #[test]
    fn scrolling_redraws_the_menu_exactly() {
        // More options than fit, so the list fades at its ends.
        static LONG: Page = Page {
            rows: &[PickActive(Boost), PickActive(OilTemp), PickActive(Coolant), PickActive(Tach), PickHotSwap(None), PickHotSwap(Some(Boost)), PickHotSwap(Some(Tach))],
        };
        let mut rig = Rig::new(OilTemp, None);
        rig.frame();
        rig.app.open_menu(&LONG, rig.t);
        assert_eq!(rig.frame().bounds(), SCREEN);
        // Dragged step by step: only where labels were and are is redrawn,
        // not one box around them all, and the screen is always exact.
        rig.app.press(rig.t);
        for dy in [-25, -60, -7, 30, -100, -38] {
            rig.drag(dy);
            let dirty = rig.frame_exact(&alloc::format!("a drag of {dy}"));
            let px: i32 = dirty.as_slice().iter().map(|r| r.width() * r.height()).sum();
            let b = dirty.bounds();
            assert!(dirty.as_slice().len() > 1 && px > 0 && px < b.width() * b.height(), "{dirty:?}");
        }
        // Past the last option nothing moves, so nothing is redrawn.
        rig.drag(-10_000);
        rig.frame_exact("dragging to the end");
        rig.drag(-50);
        assert_eq!(rig.frame().bounds(), Rect::EMPTY);
        // Partway back, then lifted: every frame of the slide is exact, and
        // the value appears at its end.
        rig.drag(110);
        rig.frame_exact("dragging back");
        rig.release();
        for _ in 0..(SLIDE_MS / 10) {
            rig.frame_exact("a frame of the slide");
        }
        assert!(rig.app.menu_selected().is_some());
        assert!(rig.app.menu_button(Target::Value).is_some());
        // Closing the menu brings the whole gauge back.
        rig.tap(Target::Header);
        assert_eq!(rig.frame().bounds(), SCREEN);
    }

    #[test]
    fn page_changes_redraw_exactly() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open();
        // One change a frame, each redrawing only what moved: into the
        // active gauge page, back, to HOT SWAP and into its page, a choice
        // made (the gauge on screen stays), then to SHIFT SHOW and its next
        // choice, and to DEMO and on.
        let steps = [
            ("ACTIVE's value", Target::Value),
            ("BACK", Target::Header),
            ("sliding to HOT SWAP", Target::Row(1)),
            ("HOT SWAP's value", Target::Value),
            ("sliding to BOOST", Target::Row(1)),
            ("SELECT", Target::Value),
            ("sliding to SHIFT SHOW", Target::Row(2)),
            ("SHIFT SHOW's value", Target::Value),
            ("sliding to DEMO", Target::Row(3)),
            ("DEMO on", Target::Value),
        ];
        for (what, target) in steps {
            rig.tap(target);
            let dirty = rig.frame_exact(what);
            assert_ne!(dirty.bounds(), SCREEN, "{what} redraws only what moved");
            rig.settle();
            rig.frame_exact(what);
        }
        assert!(rig.app.demo());
        assert_eq!(rig.app.hot_swap(), Some(Boost));
        assert_eq!(rig.app.shift_show(), ShiftShow::Off);
        // Several changes before one frame: DEMO off, on and off, and on its
        // way back to HOT SWAP...
        for target in [Target::Value, Target::Value, Target::Value, Target::Row(1)] {
            rig.tap(target);
        }
        rig.frame_exact("toggles and a slide");
        assert!(!rig.app.demo());
        // ...then into its page, back, and in again.
        rig.settle();
        for target in [Target::Value, Target::Header, Target::Value] {
            rig.tap(target);
        }
        assert_eq!(rig.app.menu_page(), Some(&menu::HOT_SWAP_GAUGES));
        rig.frame_exact("into a page and back and in again");
    }

    #[test]
    fn reopening_before_a_frame_redraws_cleanly() {
        // The menu is drawn, then two gestures arrive before the next frame:
        // EXIT, and a long press opening it again.
        let mut rig = Rig::new(OilTemp, None);
        rig.open();
        rig.tap(Target::Header);
        rig.app.long_press(rig.t);
        assert_eq!(rig.frame().bounds(), SCREEN);
        // The screen matches the same menu opened from scratch.
        let mut fresh = Rig::new(OilTemp, None);
        fresh.app.long_press(0);
        fresh.t = rig.t - 10;
        fresh.frame();
        assert_eq!(first_diff(&rig.fb, &fresh.fb), None);
    }

    #[test]
    fn back_returns_to_the_main_menu_as_it_was() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open();
        rig.bring(HotSwap);
        rig.tap(Target::Value);
        assert_eq!(rig.app.menu_page(), Some(&menu::HOT_SWAP_GAUGES));
        rig.tap(Target::Header);
        assert_eq!(rig.app.menu_page(), Some(&menu::MAIN));
        assert_eq!(rig.app.menu_selected(), Some(HotSwap));
    }

    #[test]
    fn long_press_with_the_menu_open_keeps_the_page() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open();
        rig.tap(Target::Value);
        rig.app.long_press(rig.t + 5_000);
        assert_eq!(rig.app.menu_page(), Some(&menu::ACTIVE_GAUGES));
    }

    #[test]
    fn demo_toggles_in_place() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open();
        rig.bring(Demo);
        for on in [true, false, true] {
            assert_eq!(rig.tap(Target::Value), None, "demo isn't saved");
            assert_eq!(rig.app.demo(), on);
            assert_eq!((rig.app.menu_page(), rig.app.menu_selected()), (Some(&menu::MAIN), Some(Demo)));
            let dirty = rig.frame_exact("a toggle");
            assert_ne!(dirty.bounds(), SCREEN, "a toggle redraws only the value");
        }
        assert_eq!(rig.app.gauge(), OilTemp);
    }

    #[test]
    fn demo_sweeps_from_turn_on_time() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open();
        rig.bring(Demo);
        rig.tap(Target::Value);
        let (t, rd) = (rig.t, Readings::default());
        assert_eq!(rig.app.value(t, &rd), Some(120.0));
        assert_eq!(rig.app.value(t + 15_000, &rd), Some(320.0));
        assert_eq!(rig.app.value(t + 30_000, &rd), Some(120.0));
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
        assert!((rd.get(Boost).unwrap() - 10.0).abs() < 0.01);
        // Key on, engine off: the manifold is at atmosphere.
        let rd = Readings { map_kpa: Some(101.5), baro_kpa: Some(101.5), ..Default::default() };
        assert_eq!(rd.get(Boost), Some(0.0));
        assert_eq!(Readings { map_kpa: Some(170.0), ..Default::default() }.get(Boost), None);
        assert_eq!(Readings { baro_kpa: Some(101.5), ..Default::default() }.get(Boost), None);
    }

    #[test]
    fn starts_with_the_saved_hot_swap() {
        let app = App::new(Boost, Some(Coolant), ShiftShow::default(), leak_pixels());
        assert_eq!((app.gauge(), app.active(), app.hot_swap()), (Boost, Boost, Some(Coolant)));
    }

    #[test]
    fn picking_a_hot_swap_gauge_returns_to_the_main_menu() {
        let mut rig = Rig::new(OilTemp, None);
        assert_eq!(rig.choose_hot_swap(Some(Tach)), Some(Setting::HotSwap(Some(Tach))));
        assert_eq!((rig.app.hot_swap(), rig.app.gauge()), (Some(Tach), OilTemp));
        // The page opens on the choice; the same choice again saves nothing.
        rig.open();
        rig.bring(HotSwap);
        rig.tap(Target::Value);
        assert_eq!(rig.app.menu_selected(), Some(PickHotSwap(Some(Tach))));
        assert_eq!(rig.tap(Target::Value), None);
        assert_eq!((rig.app.menu_page(), rig.app.menu_selected()), (Some(&menu::MAIN), Some(HotSwap)));
        rig.tap(Target::Header);
        // NONE clears it.
        assert_eq!(rig.choose_hot_swap(None), Some(Setting::HotSwap(None)));
        assert_eq!(rig.app.hot_swap(), None);
    }

    #[test]
    fn double_tap_swaps_to_the_hot_swap_gauge_and_back() {
        let (mut app, mut r, mut fb) = setup_with(OilTemp, Some(Coolant));
        let rd = Readings::default();
        app.frame(0, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        assert_eq!(tap_gauge(&mut app, 1_000), None);
        assert_eq!(app.gauge(), OilTemp);
        assert_eq!(tap_gauge(&mut app, 1_000 + DOUBLE_TAP_MS), None, "a swap saves nothing");
        assert_eq!((app.gauge(), app.active()), (Coolant, OilTemp));
        assert_eq!(app.frame(1_600, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT)).bounds(), SCREEN);
        tap_gauge(&mut app, 2_000);
        tap_gauge(&mut app, 2_100);
        assert_eq!(app.gauge(), OilTemp);
    }

    #[test]
    fn taps_further_apart_dont_swap() {
        let (mut app, _, _) = setup_with(OilTemp, Some(Coolant));
        tap_gauge(&mut app, 1_000);
        tap_gauge(&mut app, 1_000 + DOUBLE_TAP_MS + 1);
        assert_eq!(app.gauge(), OilTemp);
        // That second tap starts a double tap of its own.
        tap_gauge(&mut app, 1_000 + DOUBLE_TAP_MS + 101);
        assert_eq!(app.gauge(), Coolant);
        // A third quick tap starts afresh rather than swapping back.
        tap_gauge(&mut app, 1_000 + DOUBLE_TAP_MS + 201);
        assert_eq!(app.gauge(), Coolant);
    }

    #[test]
    fn double_tap_needs_a_different_hot_swap_gauge() {
        for hot_swap in [None, Some(OilTemp)] {
            let (mut app, _, _) = setup_with(OilTemp, hot_swap);
            tap_gauge(&mut app, 0);
            tap_gauge(&mut app, 100);
            assert_eq!(app.gauge(), OilTemp, "{hot_swap:?}");
        }
    }

    #[test]
    fn only_taps_on_the_gauge_count() {
        let (mut app, _, _) = setup_with(OilTemp, Some(Coolant));
        // The tap on EXIT isn't the first of a double tap.
        app.long_press(0);
        let (x, y) = app.menu_button(Target::Header).unwrap();
        app.tap(x, y, 1_000);
        assert!(!app.menu_open());
        tap_gauge(&mut app, 1_100);
        assert_eq!(app.gauge(), OilTemp);
        // A drag or hold between two taps cancels the first.
        tap_gauge(&mut app, 3_000);
        app.press(3_050);
        app.release(3_200);
        tap_gauge(&mut app, 3_300);
        assert_eq!(app.gauge(), OilTemp);
    }

    #[test]
    fn the_active_page_sets_the_active_gauge_while_hot_swap_shows() {
        let mut rig = Rig::new(OilTemp, Some(Coolant));
        tap_gauge(&mut rig.app, 0);
        tap_gauge(&mut rig.app, 100);
        rig.t = 200;
        assert_eq!(rig.app.gauge(), Coolant);
        // The active gauge is the one the page opens on, not the one on screen.
        rig.open();
        rig.tap(Target::Value);
        assert_eq!(rig.app.menu_selected(), Some(PickActive(OilTemp)));
        rig.bring(PickActive(Boost));
        assert_eq!(rig.tap(Target::Value), Some(Setting::Active(Boost)));
        assert_eq!((rig.app.gauge(), rig.app.active(), rig.app.hot_swap()), (Boost, Boost, Some(Coolant)));
        rig.tap(Target::Header);
        // Selecting the active gauge while the hot swap shows goes back to it,
        // saving nothing.
        tap_gauge(&mut rig.app, rig.t + 1_000);
        tap_gauge(&mut rig.app, rig.t + 1_100);
        rig.t += 1_200;
        assert_eq!(rig.app.gauge(), Coolant);
        rig.open();
        rig.tap(Target::Value);
        assert_eq!(rig.tap(Target::Value), None);
        assert_eq!(rig.app.gauge(), Boost);
        assert_eq!(rig.frame().bounds(), SCREEN, "the backdrop shows BOOST");
    }

    #[test]
    fn changing_the_hot_swap_gauge_while_it_shows() {
        let mut rig = Rig::new(OilTemp, Some(Coolant));
        let swap = |rig: &mut Rig| {
            rig.t += 1_000;
            tap_gauge(&mut rig.app, rig.t);
            tap_gauge(&mut rig.app, rig.t + 100);
            rig.t += 100;
        };
        swap(&mut rig);
        assert_eq!(rig.app.gauge(), Coolant);
        rig.choose_hot_swap(Some(Tach));
        assert_eq!(rig.app.gauge(), Tach, "a new choice shows at once");
        rig.choose_hot_swap(None);
        assert_eq!(rig.app.gauge(), OilTemp, "NONE goes back to the active gauge");
        rig.choose_hot_swap(Some(Coolant));
        swap(&mut rig);
        rig.choose_hot_swap(Some(OilTemp));
        assert_eq!(rig.app.gauge(), OilTemp, "choosing the active gauge goes back to it");
        swap(&mut rig);
        assert_eq!(rig.app.gauge(), OilTemp);
    }

    #[test]
    fn swapping_restarts_the_demo_sweep() {
        let (mut app, _, _) = setup_with(OilTemp, Some(Boost));
        app.set_demo(true, 0);
        tap_gauge(&mut app, 10_000);
        tap_gauge(&mut app, 10_100);
        assert_eq!(app.gauge(), Boost);
        assert_eq!(app.value(10_100, &Readings::default()), Some(Boost.spec().min()));
    }

    /// SHIFT SHOW steps in place and saves. A step that puts the dots on the
    /// gauge behind the menu, or takes them off, retakes the menu's backdrop
    /// (a full redraw); otherwise only the value redraws.
    #[test]
    fn shift_show_cycles_in_place_and_saves() {
        let mut rig = Rig::new(OilTemp, None);
        assert_eq!(rig.app.shift_show(), ShiftShow::TachOnly);
        rig.open();
        rig.bring(MenuItem::ShiftShow);
        // On oil temp: no dots under TACH ONLY or OFF, dots under ALL GAUGES.
        for (mode, retaken) in [(ShiftShow::Off, false), (ShiftShow::AllGauges, true), (ShiftShow::TachOnly, true)] {
            assert_eq!(rig.tap(Target::Value), Some(Setting::ShiftShow(mode)));
            assert_eq!(rig.app.shift_show(), mode);
            assert_eq!((rig.app.menu_page(), rig.app.menu_selected()), (Some(&menu::MAIN), Some(MenuItem::ShiftShow)));
            let dirty = rig.frame_exact("a SHIFT SHOW tap");
            assert_eq!(dirty.as_slice() == [SCREEN], retaken, "{mode:?}: {:?}", dirty.as_slice());
            assert_eq!(rig.backdrop_dots() != [color::BLACK; DOTS], mode == ShiftShow::AllGauges, "{mode:?}");
        }
    }

    #[test]
    fn the_dots_count_down_then_flash_on_the_tach() {
        let (o, g) = (DIM, color::GREEN);
        let mut rig = Rig::new(Tach, None);
        rig.rd.rpm = Some(3000.0);
        rig.frame();
        assert_eq!(rig.dots(), [o; DOTS]);
        rig.rd.rpm = Some(5500.0);
        rig.frame();
        assert_eq!(rig.dots(), [g, g, o, o, g, g]);
        rig.rd.rpm = Some(6300.0);
        let t0 = rig.t + 10;
        rig.frame(); // the flash comes on at t0
        assert_eq!(rig.dots(), [color::GOLD; DOTS]);
        rig.frame_at(t0 + FLASH_HALF_MS + 5); // off half
        assert_eq!(rig.dots(), [o; DOTS]);
        rig.rd.rpm = Some(7000.0);
        rig.frame_at(t0 + 2 * FLASH_HALF_MS + 5); // on again, red now
        assert_eq!(rig.dots(), [color::RED; DOTS]);
    }

    #[test]
    fn tach_only_follows_the_gauge_on_screen() {
        let mut rig = Rig::new(Boost, Some(Tach)); // TACH ONLY by default
        rig.rd.rpm = Some(6500.0);
        rig.frame();
        assert_eq!(rig.dots(), [color::BLACK; DOTS], "not on boost");
        let t = rig.t;
        tap_gauge(&mut rig.app, t + 10);
        tap_gauge(&mut rig.app, t + 20); // double tap: the tach
        assert_eq!(rig.app.gauge(), Tach);
        // Land in an "on" half: the zone started at the first frame (t).
        rig.frame_at(t + 2 * FLASH_HALF_MS + 5);
        assert_eq!(rig.dots(), [color::GOLD; DOTS]);
        rig.t += 10;
        tap_gauge(&mut rig.app, rig.t);
        tap_gauge(&mut rig.app, rig.t + 10);
        assert_eq!(rig.app.gauge(), Boost);
        rig.t += 20;
        rig.frame();
        assert_eq!(rig.dots(), [color::BLACK; DOTS], "gone with the tach");
    }

    #[test]
    fn all_gauges_shows_on_any_gauge_and_off_never() {
        for (mode, shown) in [(ShiftShow::AllGauges, [color::GOLD; DOTS]), (ShiftShow::Off, [color::BLACK; DOTS])] {
            let mut rig = Rig::with_shift_show(Coolant, mode);
            rig.rd.rpm = Some(6500.0);
            rig.frame(); // the flash's first, "on" half
            assert_eq!(rig.dots(), shown, "{mode:?}");
        }
    }

    /// COOLANT TEMP is too long for the main page beside SHIFT SHOW's
    /// selector, so it scrolls back and forth: every frame exactly what
    /// drawing the menu in one go gives, each step redrawing only the
    /// selector's row, and nothing while it holds at either end.
    #[test]
    fn an_overflowing_value_scrolls_back_and_forth_exactly() {
        let mut rig = Rig::new(Coolant, None);
        rig.open(); // ACTIVE in the selector: COOLANT TEMP
        let row = (HEIGHT as i32 / 2 - crate::px_i(35.0), HEIGHT as i32 / 2 + crate::px_i(35.0));
        let (mut steps, mut still) = (0, 0);
        let end = rig.t + 2 * menu::VALUE_HOLD_MS + 3_000;
        while rig.t < end {
            rig.t += 23; // with the frame's 10: about 30 fps
            let dirty = rig.frame_exact("a scroll step");
            if dirty.is_empty() {
                still += 1;
            } else {
                steps += 1;
                let b = dirty.bounds();
                assert!(b.y0 >= row.0 && b.y1 <= row.1, "{b:?} is outside the selector's row");
            }
        }
        assert!(steps >= 40 && still >= 60, "{steps} steps, {still} still frames");
    }

    /// Going back to a page starts its value's scroll over.
    #[test]
    fn going_back_starts_the_scroll_over() {
        let mut rig = Rig::new(Coolant, None);
        rig.open(); // ACTIVE in the selector: COOLANT TEMP
        let home = rig.app.menu_button(Target::Value);
        rig.t += menu::VALUE_HOLD_MS + 500;
        rig.frame();
        assert_ne!(rig.app.menu_button(Target::Value), home, "scrolled");
        rig.tap(Target::Value); // the ACTIVE gauge page
        rig.frame();
        rig.tap(Target::Header); // BACK
        rig.frame();
        assert_eq!(rig.app.menu_button(Target::Value), home, "from the start");
    }

    #[test]
    fn dots_stay_dim_under_the_menu() {
        // The backdrop's dots look as they do with the engine idling.
        let mut idle = Rig::new(Tach, None);
        idle.open();
        let mut rig = Rig::new(Tach, None);
        rig.rd.rpm = Some(6500.0);
        rig.open(); // its first frame flashes on; the menu's backdrop must not
        assert_eq!(rig.backdrop_dots(), idle.backdrop_dots());
        assert_ne!(rig.backdrop_dots(), [color::BLACK; DOTS]);
        rig.tap(Target::Header); // EXIT
        // An "on" half: the zone started at the open's first frame, at 10.
        rig.frame_at(10 + 8 * FLASH_HALF_MS + 5);
        assert_eq!(rig.dots(), [color::GOLD; DOTS]);
    }

    #[test]
    fn demo_drives_the_dots_on_the_tach() {
        let mut rig = Rig::new(Tach, None);
        rig.rd.rpm = None;
        rig.app.set_demo(true, 0);
        rig.t = 12_000 - 10;
        rig.frame(); // the sweep is past 6200 (6400 rpm): the flash comes on
        assert_eq!(rig.dots(), [color::GOLD; DOTS]);
    }
}
