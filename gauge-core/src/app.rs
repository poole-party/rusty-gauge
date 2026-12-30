//! The app state machine: the active and hot swap gauges, the menu's open
//! pages, and demo mode.
//!
//! The firmware calls [`App::press`], [`App::drag`], [`App::long_press`],
//! [`App::tap`] and [`App::release`] for each touch gesture and [`App::frame`] at a fixed rate
//! with the latest sensor readings. `frame` draws into the framebuffer and
//! returns the area that changed so the caller can flush just that.

use crate::brightness::{Brightness, Headlights, Level, Profile};
use crate::can;
use crate::canvas::Canvas;
use crate::color::Color;
use crate::demo;
use crate::gauges::GaugeKind;
use crate::geom::{Rect, Rects, SCREEN};
use crate::menu::slider::{Part, Slider};
use crate::menu::{self, Header, Menu, MenuItem, Page, State, Target};
use crate::mixture::{LeanWarning, demo_warning};
use crate::render::{Renderer, View};
use crate::saved::{Saved, Setting};
use crate::shift::{DIM, DOTS, ShiftLight, ShiftShow};
use crate::touch::Move;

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
    /// Whether the headlights are on. No gauge shows it: it dims the display.
    pub headlights: Option<bool>,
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

/// The settings a tap changed, for the caller to save: none, one, or both of
/// the brightness levels, when lowering the standard one brings the dimmed one
/// down with it.
pub type Changed = [Option<Setting>; 2];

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
        /// The BRIGHTNESS or AUTO DIM page, while one is open over the main one.
        slider: Option<Slider>,
        /// What is on screen, once drawn.
        shown: Option<Shown>,
        /// When the menu was opened or last touched.
        touched_ms: u64,
    },
}

/// The menu as drawn on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shown {
    /// A page of options, and the state it was drawn in.
    List(Menu, State),
    /// The BRIGHTNESS or AUTO DIM page.
    Slider(Slider),
}

impl Shown {
    /// Everywhere it draws.
    fn drawn(&self) -> Rects {
        match self {
            Shown::List(menu, state) => menu.drawn(state),
            Shown::Slider(slider) => slider.drawn(),
        }
    }

    /// What to redraw to turn `old`, on screen, into this.
    fn changes(&self, old: &Shown) -> Rects {
        match (self, old) {
            (Shown::List(menu, state), Shown::List(old, old_state)) if menu.page() == old.page() => menu.changes(old, old_state, state),
            (Shown::Slider(slider), Shown::Slider(old)) if slider.sets() == old.sets() => slider.changes(old),
            // Another page.
            _ => {
                let mut rects = old.drawn();
                for &r in self.drawn().as_slice() {
                    rects.add(r);
                }
                rects
            }
        }
    }

    /// Draws it over the backdrop, clipped to `clips`.
    fn draw(&self, cv: &mut Canvas, labels: &mut menu::Labels, clips: &[Rect]) {
        match self {
            Shown::List(menu, state) => menu.draw(cv, labels, state, clips),
            Shown::Slider(slider) => slider.draw(cv, labels, clips),
        }
    }
}

pub struct App {
    /// The gauge chosen with SELECT on the menu's ACTIVE page, shown at
    /// power-up.
    active: GaugeKind,
    /// The gauge chosen with SELECT on the menu's HOT SWAP page, if any.
    hot_swap: Option<GaugeKind>,
    /// Which gauges show the shift light, as SHIFT SHOW on the menu has it.
    shift_show: ShiftShow,
    /// The standard brightness, as last saved. While the BRIGHTNESS or AUTO DIM
    /// page is open, the display shows the level that page is trying instead.
    brightness: Brightness,
    /// The brightness while the headlights are on, as last saved: never above
    /// the standard one.
    dimmed: Brightness,
    /// Whether the headlights are on, from the readings every frame.
    headlights: Headlights,
    /// What this board's display needs from the brightness.
    display: Profile,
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
    /// Starts with the settings `saved`, on the active gauge and with demo mode
    /// off. Until they are saved, the active gauge is the oil temp and the
    /// two brightness levels are `display`'s own. `backdrop` must hold `WIDTH * HEIGHT`
    /// pixels; on the device it lives in PSRAM.
    pub fn new(saved: Saved, display: Profile, backdrop: &'static mut [Color]) -> Self {
        assert_eq!(backdrop.len(), crate::WIDTH * crate::HEIGHT, "backdrop size");
        let brightness = saved.brightness.unwrap_or(display.default);
        Self {
            active: saved.active.unwrap_or(GaugeKind::OilTemp),
            hot_swap: saved.hot_swap,
            shift_show: saved.shift_show.unwrap_or_default(),
            brightness,
            dimmed: saved.dimmed.unwrap_or(display.default_dimmed).min(brightness),
            headlights: Headlights::default(),
            display,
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

    /// The standard brightness, as last saved.
    pub fn brightness(&self) -> Brightness {
        self.brightness
    }

    /// The brightness while the headlights are on, as last saved.
    pub fn dimmed(&self) -> Brightness {
        self.dimmed
    }

    /// The BRIGHTNESS or AUTO DIM page, if one is open.
    fn slider(&self) -> Option<&Slider> {
        match &self.screen {
            Screen::Menu { slider, .. } => slider.as_ref(),
            Screen::Gauge => None,
        }
    }

    /// The level the page that sets `sets` is trying, if it is open.
    pub fn trying(&self, sets: Level) -> Option<Brightness> {
        self.slider().filter(|s| s.sets() == sets).map(Slider::level)
    }

    /// What the panel should be set to now, in percent of all it can do. This
    /// is the only place that decides it: the level an open page is trying,
    /// whichever it sets and whatever the headlights, otherwise the dimmed one
    /// while they are on and the standard one while they aren't.
    pub fn panel_pct(&self) -> u8 {
        let saved = if self.headlights.on() { self.dimmed } else { self.brightness };
        self.display.panel_pct(self.slider().map_or(saved, Slider::level))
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

    /// The menu page on screen, if the menu is open on one: not the
    /// BRIGHTNESS or AUTO DIM page, which aren't lists.
    pub fn menu_page(&self) -> Option<&'static Page> {
        match self.screen {
            Screen::Menu { stack, slider: None, .. } => Some(stack.top().page()),
            _ => None,
        }
    }

    /// Where to tap for `target` on the open menu's page, if it is on screen.
    pub fn menu_button(&self, target: Target) -> Option<(i32, i32)> {
        match self.screen {
            Screen::Menu { stack, slider: None, .. } => stack.top().button_center(target, &self.menu_state()),
            _ => None,
        }
    }

    /// The option sitting still in the open menu's selector, if one is.
    pub fn menu_selected(&self) -> Option<MenuItem> {
        match self.screen {
            Screen::Menu { stack, slider: None, .. } => stack.top().settled(),
            _ => None,
        }
    }

    /// Opens the menu on `page`, the first page it shows (under EXIT).
    /// [`App::long_press`] opens it on [`menu::MAIN`].
    pub fn open_menu(&mut self, page: &'static Page, now_ms: u64) {
        let stack = Stack::new(Menu::root(page, &self.menu_state()));
        self.screen = Screen::Menu { stack, slider: None, shown: None, touched_ms: now_ms };
    }

    /// The settings the menu shows as its main page's values, and opens the
    /// gauge pages on.
    fn menu_state(&self) -> State {
        State { active: self.active, hot_swap: self.hot_swap, demo: self.demo, shift_show: self.shift_show, brightness: self.brightness, dimmed: self.dimmed }
    }

    /// Handles a finger touching down at `(x, y)`. On the BRIGHTNESS or AUTO DIM
    /// page's slider it takes hold of it, and on its − or + it steps, at once.
    pub fn press(&mut self, x: i32, y: i32, now_ms: u64) {
        self.pressed = true;
        if let Screen::Menu { slider: Some(slider), .. } = &mut self.screen {
            slider.press(x, y, now_ms);
        }
        self.touch_menu(now_ms);
    }

    /// Handles a finger lifting after anything but a tap. If it was dragging
    /// the menu, the option nearest the selector slides into it; if it had
    /// hold of anything on the BRIGHTNESS or AUTO DIM page, it lets go.
    pub fn release(&mut self, now_ms: u64) {
        self.pressed = false;
        self.last_tap_ms = None;
        match &mut self.screen {
            Screen::Menu { slider: Some(slider), .. } => slider.release(),
            Screen::Menu { stack, .. } => stack.top_mut().release(now_ms),
            Screen::Gauge => {}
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

    /// Handles a tap (which also ends the press). Returns the settings that
    /// changed, if any did, so the caller can persist them.
    ///
    /// On the gauge: a second tap within [`DOUBLE_TAP_MS`] of the first swaps
    /// between the active and hot swap gauge, if there is a hot swap gauge
    /// other than the active one. Swapping saves nothing.
    ///
    /// On the menu: EXIT closes it and BACK goes back to the page underneath.
    /// Another option's row slides it into the selector. The value beside the
    /// selector acts on the option settled there: ACTIVE or HOT SWAP opens
    /// its gauge page, BRIGHTNESS and AUTO DIM open theirs, SHIFT SHOW steps to
    /// its next choice (and saves it), DEMO turns demo mode on or off, and
    /// SELECT makes the choice that gauge and goes back. Anywhere else does
    /// nothing.
    ///
    /// On the BRIGHTNESS and AUTO DIM pages: SAVE keeps the level (and saves
    /// it) and goes back, and BACK goes back to the level there was. The rest
    /// of the page acts when pressed. Keeping a standard level below the dimmed
    /// one brings the dimmed one down to it, and saves both.
    pub fn tap(&mut self, x: i32, y: i32, now_ms: u64) -> Changed {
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

    /// Keeps `level` as the one `sets` names, and the dimmed level no higher
    /// than the standard one. Raising the standard level leaves the dimmed one
    /// where it is, brought down or not. Returns what changed.
    fn keep(&mut self, sets: Level, level: Brightness) -> Changed {
        let (brightness, dimmed) = match sets {
            Level::Standard => (level, self.dimmed.min(level)),
            Level::Dimmed => (self.brightness, level.min(self.brightness)),
        };
        let changed = [(brightness != self.brightness).then_some(Setting::Brightness(brightness)), (dimmed != self.dimmed).then_some(Setting::Dimmed(dimmed))];
        (self.brightness, self.dimmed) = (brightness, dimmed);
        changed
    }

    fn act_on_tap(&mut self, x: i32, y: i32, now_ms: u64) -> Changed {
        let state = self.menu_state();
        let Screen::Menu { stack, slider, .. } = &mut self.screen else {
            match self.last_tap_ms.take() {
                Some(t) if now_ms.saturating_sub(t) <= DOUBLE_TAP_MS => {
                    if self.hot_swap.is_some_and(|k| k != self.active) {
                        self.showing_hot_swap = !self.showing_hot_swap;
                    }
                }
                _ => self.last_tap_ms = Some(now_ms),
            }
            return [None; 2];
        };
        if let Some(page) = slider {
            page.release();
            let (sets, level) = (page.sets(), page.level());
            let part = Slider::hit_test(x, y);
            if let Some(Part::Save | Part::Header) = part {
                *slider = None;
                stack.top_mut().restart_value();
            }
            self.touch_menu(now_ms);
            return if part == Some(Part::Save) { self.keep(sets, level) } else { [None; 2] };
        }
        let menu = stack.top_mut();
        let changed = match menu.hit_test(x, y) {
            Some(Target::Header) => match menu.header() {
                Header::Exit => {
                    self.close_menu();
                    return [None; 2];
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
                Some(MenuItem::Brightness) => {
                    *slider = Some(Slider::new(Level::Standard, self.brightness, Brightness::FULL, self.display.burns_in));
                    None
                }
                Some(MenuItem::AutoDim) => {
                    *slider = Some(Slider::new(Level::Dimmed, self.dimmed, self.brightness, self.display.burns_in));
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
        [changed, None]
    }

    /// Handles a finger's move `m`: scrolls the menu's page on screen, or takes
    /// the BRIGHTNESS or AUTO DIM page's slider along if the finger has hold of
    /// it, and keeps the menu open.
    pub fn drag(&mut self, m: Move, now_ms: u64) {
        match &mut self.screen {
            Screen::Menu { slider: Some(slider), .. } => slider.drag(m.x, m.y),
            // A list stays put when the finger moves sideways, or as little
            // as in a tap.
            Screen::Menu { stack, .. } if m.dy != 0 => stack.top_mut().drag(m.dy),
            _ => {}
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
        self.headlights.update(readings.headlights, now_ms);
        let state = self.menu_state();
        match &mut self.screen {
            Screen::Menu { slider: Some(slider), .. } => slider.tick(now_ms),
            Screen::Menu { stack, .. } => stack.top_mut().tick(now_ms, &state),
            Screen::Gauge => {}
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
        if let Screen::Menu { stack, slider, shown, touched_ms } = self.screen {
            let now = slider.map_or(Shown::List(stack.top(), state), Shown::Slider);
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
                Some(old) if old == now => return Rects::EMPTY,
                Some(old) => {
                    // Scrolled, toggled or changed page: put back the
                    // backdrop where anything that changed was and now is,
                    // then draw there anew.
                    let dirty = now.changes(&old);
                    for &area in dirty.as_slice() {
                        cv.copy_rect_from(self.backdrop, area);
                    }
                    dirty
                }
            };
            now.draw(cv, &mut self.labels, dirty.as_slice());
            self.screen = Screen::Menu { stack, slider, shown: Some(now), touched_ms };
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
    // Explicit, over the glob imports: `MenuItem::Brightness` shares the name.
    use crate::brightness::{Brightness, HEADLIGHTS_SETTLE_MS, level};
    use crate::canvas::first_diff;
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

    /// The middle of the screen.
    const CENTER: (i32, i32) = (WIDTH as i32 / 2, HEIGHT as i32 / 2);
    const SIXTY: Brightness = level(60);
    const THIRTY: Brightness = level(30);
    /// A display that can burn in, at 60%, dimmed to 30%, until told otherwise.
    const AMOLED: Profile = Profile { default: SIXTY, default_dimmed: THIRTY, min_panel_pct: 5, burns_in: true };

    fn new_app(active: GaugeKind, hot_swap: Option<GaugeKind>, shift_show: ShiftShow) -> App {
        App::new(Saved { active: Some(active), hot_swap, shift_show: Some(shift_show), ..Saved::default() }, AMOLED, leak_pixels())
    }

    /// A finger's move `dy` pixels down, somewhere on the menu's list.
    fn down(dy: i32) -> Move {
        Move { x: CENTER.0, y: CENTER.1 + dy, dy }
    }

    fn leak_pixels() -> &'static mut [Color] {
        Box::leak(vec![0u16; WIDTH * HEIGHT].into_boxed_slice())
    }

    fn setup() -> (App, Renderer, Vec<Color>) {
        setup_with(OilTemp, None)
    }

    fn setup_with(active: GaugeKind, hot_swap: Option<GaugeKind>) -> (App, Renderer, Vec<Color>) {
        (new_app(active, hot_swap, ShiftShow::default()), Renderer::new(leak_pixels(), leak_pixels()), vec![0u16; WIDTH * HEIGHT])
    }

    /// The one setting a tap changed, if it did. Only lowering the brightness
    /// changes two, which its own test checks.
    fn only([first, second]: Changed) -> Option<Setting> {
        assert!(first.is_none() || second.is_none(), "{first:?} and {second:?}");
        first.or(second)
    }

    /// A tap in the middle of the gauge.
    fn tap_gauge(app: &mut App, t: u64) -> Option<Setting> {
        only(app.tap(WIDTH as i32 / 2, HEIGHT as i32 / 2, t))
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
            let rd = Readings { oil_temp_f: Some(212.0), map_kpa: Some(34.0), baro_kpa: Some(101.6), rpm: Some(3000.0), coolant_f: Some(197.0), intake_f: Some(97.0), afr: Some(14.7), headlights: Some(false) };
            Rig { app, r, fb, rd, t: 0 }
        }

        fn with_shift_show(active: GaugeKind, shift_show: ShiftShow) -> Self {
            Rig { app: new_app(active, None, shift_show), ..Self::new(active, None) }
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
            only(self.app.tap(x, y, self.t))
        }

        /// Taps `target` on the open menu.
        fn tap(&mut self, target: Target) -> Option<Setting> {
            let (x, y) = self.app.menu_button(target).unwrap_or_else(|| panic!("{target:?} not on screen"));
            self.tap_at(x, y)
        }

        fn drag(&mut self, dy: i32) {
            self.t += 10;
            self.app.drag(down(dy), self.t);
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
            let (cv, labels) = (&mut Canvas::new(&mut fb, WIDTH, HEIGHT), &mut menu::Labels::new());
            match self.app.screen {
                Screen::Menu { slider: Some(slider), .. } => slider.draw(cv, labels, &[SCREEN]),
                _ => self.menu().draw(cv, labels, &self.app.menu_state(), &[SCREEN]),
            }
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
        rig.tap(Target::Row(1));
        // On its way, with no value showing, a tap where the value was does
        // nothing: it doesn't act, nor turn the list back.
        assert_eq!(rig.app.menu_selected(), None);
        rig.frame_exact("the first frame of the slide");
        assert_eq!(rig.app.menu_button(Target::Value), None);
        assert_eq!(rig.tap_at(value.0, value.1), None);
        assert_eq!(rig.app.menu_page(), Some(&menu::MAIN));
        // It arrives after SLIDE_MS, its value showing, every frame drawn exactly.
        for _ in 0..(SLIDE_MS / 10) {
            rig.frame_exact("a frame of the slide");
        }
        assert_eq!(rig.app.menu_selected(), Some(HotSwap));
        assert!(rig.app.menu_button(Target::Value).is_some());
    }

    #[test]
    fn lifting_after_a_drag_snaps_to_the_nearest_option() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open();
        // Past halfway to HOT SWAP...
        rig.press(CENTER);
        rig.drag(-crate::px_i(50.0));
        rig.frame();
        assert_eq!(rig.app.menu_selected(), None);
        rig.release();
        rig.settle();
        assert_eq!(rig.app.menu_selected(), Some(HotSwap));
        // ...and not quite halfway on to BRIGHTNESS.
        rig.press(CENTER);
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
        assert_eq!(app.tap(WIDTH as i32 / 2, HEIGHT as i32 / 2, 10), [None; 2]);
        assert!(!app.menu_open());
        assert_eq!(app.frame(20, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT)).bounds(), Rect::EMPTY);
    }

    #[test]
    fn lifting_after_the_long_press_selects_nothing() {
        let (mut app, mut r, mut fb) = setup();
        let rd = Readings::default();
        app.press(CENTER.0, CENTER.1, 0);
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
        app.drag(down(-10), 5000);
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
        app.press(CENTER.0, CENTER.1, 2000);
        assert!(frame(&mut app, 2000 + 3 * MENU_TIMEOUT_MS));
        // The countdown starts again when it lifts.
        app.release(60_000);
        assert!(frame(&mut app, 60_000 + MENU_TIMEOUT_MS - 1));
        assert!(!frame(&mut app, 60_000 + MENU_TIMEOUT_MS));

        // A press alone also restarts it.
        app.long_press(100_000);
        app.press(CENTER.0, CENTER.1, 105_000);
        app.release(105_100);
        assert!(frame(&mut app, 100_000 + MENU_TIMEOUT_MS));
        assert!(!frame(&mut app, 105_100 + MENU_TIMEOUT_MS));
    }

    #[test]
    fn dragging_the_gauge_does_nothing() {
        let (mut app, mut r, mut fb) = setup();
        let rd = Readings::default();
        app.frame(0, &rd, &mut r, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        app.drag(down(-40), 10);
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
        rig.press(CENTER);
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
        // made (the gauge on screen stays), then past BRIGHTNESS and AUTO DIM
        // to SHIFT SHOW and its next choice, and to DEMO and on.
        let steps = [
            ("ACTIVE's value", Target::Value),
            ("BACK", Target::Header),
            ("sliding to HOT SWAP", Target::Row(1)),
            ("HOT SWAP's value", Target::Value),
            ("sliding to BOOST", Target::Row(1)),
            ("SELECT", Target::Value),
            ("sliding to BRIGHTNESS", Target::Row(2)),
            ("sliding to AUTO DIM", Target::Row(3)),
            ("sliding to SHIFT SHOW", Target::Row(4)),
            ("SHIFT SHOW's value", Target::Value),
            ("sliding to DEMO", Target::Row(5)),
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
        // way back up...
        for target in [Target::Value, Target::Value, Target::Value, Target::Row(3)] {
            rig.tap(target);
        }
        rig.frame_exact("toggles and a slide");
        assert!(!rig.app.demo());
        // ...then to HOT SWAP, into its page, back, and in again.
        rig.settle();
        rig.tap(Target::Row(2));
        rig.settle();
        rig.tap(Target::Row(1));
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
        let app = new_app(Boost, Some(Coolant), ShiftShow::default());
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
        app.press(CENTER.0, CENTER.1, 3_050);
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

    /// COOLANT TEMP is too long for the main page beside BRIGHTNESS's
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

    impl Rig {
        /// Opens the menu and, from it, the page that sets `sets`.
        fn open_level(&mut self, sets: Level) {
            self.open();
            self.bring(if sets == Level::Standard { MenuItem::Brightness } else { AutoDim });
            assert_eq!(self.tap(Target::Value), None);
            self.frame();
        }

        fn open_brightness(&mut self) {
            self.open_level(Level::Standard);
        }

        /// Through the menu, sets `sets` to `pct` and saves it, then exits.
        /// Returns what that changed.
        fn set_level(&mut self, sets: Level, pct: u8) -> Changed {
            self.open_level(sets);
            self.press(bar(pct));
            self.release();
            let (x, y) = Part::Save.center();
            let changed = self.app.tap(x, y, self.t);
            self.tap(Target::Header);
            self.frame();
            changed
        }

        /// Turns the headlights on or off and gives them time to settle.
        fn headlights(&mut self, on: bool) {
            self.rd.headlights = Some(on);
            self.frame();
            self.t += HEADLIGHTS_SETTLE_MS;
            self.frame();
        }

        fn press(&mut self, (x, y): (i32, i32)) {
            self.t += 10;
            self.app.press(x, y, self.t);
        }

        fn move_to(&mut self, (x, y): (i32, i32)) {
            self.t += 10;
            self.app.drag(Move { x, y, dy: 0 }, self.t);
        }

        /// The level the open BRIGHTNESS or AUTO DIM page shows, in percent.
        fn trying(&self) -> u8 {
            self.app.slider().expect("a level's page is open").level().pct()
        }

        /// Presses and lifts on `part` of the open BRIGHTNESS or AUTO DIM page.
        fn tap_part(&mut self, part: Part) -> Option<Setting> {
            let (x, y) = part.center();
            self.press((x, y));
            self.tap_at(x, y)
        }
    }

    /// Where a finger picks `pct` on the BRIGHTNESS or AUTO DIM page's slider.
    fn bar(pct: u8) -> (i32, i32) {
        Slider::bar_at(level(pct))
    }

    /// It opens over the same dimmed gauge as the other pages, redrawing only
    /// where the two pages draw.
    #[test]
    fn brightness_opens_its_own_page() {
        let mut rig = Rig::new(OilTemp, None);
        assert_eq!((rig.app.brightness(), rig.app.trying(Level::Standard)), (SIXTY, None));
        rig.open();
        rig.bring(MenuItem::Brightness);
        assert_eq!(rig.tap(Target::Value), None);
        assert_eq!(rig.app.trying(Level::Standard), Some(SIXTY));
        assert!(rig.app.menu_open());
        assert_eq!((rig.app.menu_page(), rig.app.menu_selected()), (None, None), "it isn't a list");
        let dirty = rig.frame_exact("opening");
        assert!(!dirty.is_empty() && dirty.bounds() != SCREEN, "{dirty:?}");
        assert_eq!(rig.frame().as_slice(), &[]);
    }

    /// Dragging the slider shows each level on the panel at once. SAVE keeps
    /// it: that, and only that, saves it.
    #[test]
    fn dragging_the_slider_and_saving_sets_the_brightness() {
        let mut rig = Rig::new(OilTemp, None);
        assert_eq!(rig.app.panel_pct(), 62); // 60% of the way from 5 to 100
        rig.open_brightness();
        rig.press(bar(60));
        for (pct, panel) in [(65, 67), (75, 76), (85, 86), (90, 91)] {
            rig.move_to(bar(pct));
            assert_eq!((rig.trying(), rig.app.panel_pct()), (pct, panel));
            assert_eq!(rig.app.brightness(), SIXTY, "not kept yet");
        }
        rig.release();
        assert_eq!((rig.trying(), rig.app.panel_pct()), (90, 91), "lifting changes nothing");
        // SAVE keeps it, on the main menu again.
        let ninety = level(90);
        assert_eq!(rig.tap_part(Part::Save), Some(Setting::Brightness(ninety)));
        assert_eq!((rig.app.brightness(), rig.app.trying(Level::Standard), rig.app.panel_pct()), (ninety, None, 91));
        assert_eq!((rig.app.menu_page(), rig.app.menu_selected()), (Some(&menu::MAIN), Some(MenuItem::Brightness)));
        // The page opens on it next time, and saving it again writes nothing.
        rig.frame();
        rig.tap(Target::Value);
        assert_eq!(rig.trying(), 90);
        assert_eq!(rig.tap_part(Part::Save), None);
        assert_eq!(rig.app.trying(Level::Standard), None);
    }

    /// − and + go by one percent, once a tap, and any level can be saved.
    #[test]
    fn the_signs_fine_tune_the_brightness() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open_brightness();
        for (part, pct) in [(Part::More, 61), (Part::More, 62), (Part::More, 63), (Part::Less, 62)] {
            assert_eq!(rig.tap_part(part), None);
            rig.frame_exact("a step");
            assert_eq!(rig.trying(), pct);
        }
        // Held, it goes on until the finger lifts.
        rig.press(Part::Less.center());
        for _ in 0..200 {
            rig.frame();
        }
        rig.release();
        let pct = rig.trying();
        assert!((40..50).contains(&pct), "{pct}% after 2 s");
        for _ in 0..200 {
            rig.frame();
        }
        assert_eq!(rig.trying(), pct);
        assert_eq!(rig.tap_part(Part::Save), Some(Setting::Brightness(level(pct))));
    }

    /// BACK leaves without keeping the level: the panel goes back to the
    /// brightness it had.
    #[test]
    fn back_cancels_a_new_brightness() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open_brightness();
        rig.press(bar(100));
        rig.release();
        assert_eq!(rig.app.panel_pct(), 100);
        assert_eq!(rig.tap_part(Part::Header), None);
        assert_eq!((rig.app.brightness(), rig.app.trying(Level::Standard), rig.app.panel_pct()), (SIXTY, None, 62));
        assert_eq!((rig.app.menu_page(), rig.app.menu_selected()), (Some(&menu::MAIN), Some(MenuItem::Brightness)));
        rig.frame_exact("BACK");
    }

    /// So does the timeout, back on the gauge.
    #[test]
    fn the_timeout_cancels_a_new_brightness() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open_brightness();
        let (x, y) = bar(100);
        rig.press((x, y));
        assert_eq!(rig.tap_at(x, y), None);
        assert_eq!(rig.app.panel_pct(), 100);
        rig.t += MENU_TIMEOUT_MS;
        assert_eq!(rig.frame().as_slice(), &[SCREEN], "the gauge is back");
        assert!(!rig.app.menu_open());
        assert_eq!((rig.app.brightness(), rig.app.trying(Level::Standard), rig.app.panel_pct()), (SIXTY, None, 62));
        // The same screen as if the menu had never been opened.
        let mut fresh = Rig::new(OilTemp, None);
        fresh.frame();
        assert_eq!(first_diff(&rig.fb, &fresh.fb), None);
    }

    /// However the page got to a level, the screen is what drawing the page in
    /// one go gives, and a step redraws only what it changes.
    #[test]
    fn the_brightness_page_redraws_exactly() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open_brightness();
        rig.press(bar(60));
        for pct in [65, 80, 85, 100, 75, 60, 40, 15, 0, 35] {
            rig.move_to(bar(pct));
            let dirty = rig.frame_exact("a step of the slider");
            assert!(!dirty.is_empty() && dirty.bounds().height() < HEIGHT as i32 / 2, "{pct}%: {dirty:?}");
        }
        rig.release();
        // Back on the menu, and in again, more than once before a frame.
        rig.tap_part(Part::Save);
        rig.frame_exact("SAVE");
        assert_eq!(rig.menu().page(), &menu::MAIN);
        rig.tap(Target::Value);
        rig.tap_part(Part::Header);
        rig.frame_exact("in and out");
    }

    /// The headlights dim the display to AUTO DIM's level and bring it back,
    /// once they have settled, without redrawing anything.
    #[test]
    fn the_headlights_dim_the_display() {
        let mut rig = Rig::new(OilTemp, None);
        rig.frame();
        assert_eq!((rig.app.brightness(), rig.app.dimmed(), rig.app.panel_pct()), (SIXTY, THIRTY, 62));
        rig.rd.headlights = Some(true);
        let on = rig.t + 10;
        assert_eq!(rig.frame().as_slice(), &[]);
        rig.frame_at(on + HEADLIGHTS_SETTLE_MS - 1);
        assert_eq!(rig.app.panel_pct(), 62, "not settled yet");
        assert_eq!(rig.frame_at(on + HEADLIGHTS_SETTLE_MS).as_slice(), &[]);
        assert_eq!(rig.app.panel_pct(), 34); // 30% of the way from 5 to 100
        // Losing the reading leaves it dimmed.
        rig.rd.headlights = None;
        rig.frame_at(on + 60_000);
        assert_eq!(rig.app.panel_pct(), 34);
        rig.headlights(false);
        assert_eq!(rig.app.panel_pct(), 62);
    }

    /// Powered up with the headlights already on, it dims with the first reading.
    #[test]
    fn a_display_powered_up_at_night_dims_at_the_first_reading() {
        let mut rig = Rig::new(OilTemp, None);
        rig.rd.headlights = None;
        rig.frame();
        assert_eq!(rig.app.panel_pct(), 62);
        rig.rd.headlights = Some(true);
        rig.frame();
        assert_eq!(rig.app.panel_pct(), 34);
    }

    /// AUTO DIM opens a page like BRIGHTNESS's on the dimmed level, which the
    /// display shows at once, headlights or not. It goes no higher than the
    /// standard level.
    #[test]
    fn auto_dim_sets_the_dimmed_level_up_to_the_standard_one() {
        for on in [false, true] {
            let mut rig = Rig::new(OilTemp, None);
            rig.headlights(on);
            rig.open();
            rig.bring(AutoDim);
            assert_eq!(rig.tap(Target::Value), None);
            assert_eq!((rig.app.trying(Level::Dimmed), rig.app.trying(Level::Standard)), (Some(THIRTY), None));
            assert_eq!((rig.app.menu_page(), rig.app.panel_pct()), (None, 34), "headlights {on}");
            let dirty = rig.frame_exact("opening");
            assert!(!dirty.is_empty() && dirty.bounds() != SCREEN, "{dirty:?}");
            rig.press(bar(30));
            for (at, pct, panel) in [(45, 45, 48), (60, 60, 62), (75, 60, 62), (100, 60, 62), (15, 15, 19)] {
                rig.move_to(bar(at));
                rig.frame_exact("a step of the slider");
                assert_eq!((rig.trying(), rig.app.panel_pct()), (pct, panel));
            }
            rig.release();
            assert_eq!(rig.tap_part(Part::More), None);
            assert_eq!(rig.tap_part(Part::Save), Some(Setting::Dimmed(level(16))));
            assert_eq!((rig.app.brightness(), rig.app.dimmed()), (SIXTY, level(16)));
            assert_eq!((rig.app.menu_page(), rig.app.menu_selected()), (Some(&menu::MAIN), Some(AutoDim)));
            rig.frame_exact("SAVE");
            assert_eq!(rig.app.panel_pct(), if on { 20 } else { 62 }, "back to what the headlights call for");
            // Saving it again writes nothing.
            rig.tap(Target::Value);
            assert_eq!((rig.trying(), rig.tap_part(Part::Save)), (16, None));
        }
    }

    /// BACK and the timeout drop a new dimmed level, as they do a standard one.
    #[test]
    fn back_and_the_timeout_cancel_a_new_dimmed_level() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open_level(Level::Dimmed);
        rig.press(bar(10));
        rig.release();
        assert_eq!((rig.app.panel_pct(), rig.tap_part(Part::Header)), (15, None));
        assert_eq!((rig.app.dimmed(), rig.app.panel_pct()), (THIRTY, 62));
        rig.frame_exact("BACK");
        rig.tap(Target::Value);
        rig.press(bar(10));
        rig.release();
        rig.t += MENU_TIMEOUT_MS;
        rig.frame();
        assert!(!rig.app.menu_open());
        assert_eq!((rig.app.dimmed(), rig.app.panel_pct()), (THIRTY, 62));
    }

    /// The BRIGHTNESS page shows the level it is trying even with the
    /// headlights on, then the display dims again.
    #[test]
    fn brightness_shows_its_level_with_the_headlights_on() {
        let mut rig = Rig::new(OilTemp, None);
        rig.headlights(true);
        rig.open_brightness();
        assert_eq!(rig.app.panel_pct(), 62);
        rig.press(bar(80));
        assert_eq!(rig.app.panel_pct(), 81);
        rig.release();
        assert_eq!(rig.tap_part(Part::Save), Some(Setting::Brightness(level(80))));
        assert_eq!(rig.app.panel_pct(), 34);
    }

    /// Lowering the standard level below the dimmed one brings the dimmed one
    /// down to it, and saves both. Raising it again, or lowering it no further
    /// than the dimmed one, leaves the dimmed one alone.
    #[test]
    fn the_dimmed_level_follows_the_standard_one_down_but_not_up() {
        let (standard, dimmed) = (|pct| Some(Setting::Brightness(level(pct))), |pct| Some(Setting::Dimmed(level(pct))));
        let mut rig = Rig::new(OilTemp, None);
        for (pct, changed, after) in [
            (90, [standard(90), None], 30),
            (40, [standard(40), None], 30),
            (30, [standard(30), None], 30),
            (20, [standard(20), dimmed(20)], 20),
            (85, [standard(85), None], 20),
            (20, [standard(20), None], 20),
            (0, [standard(0), dimmed(0)], 0),
            (100, [standard(100), None], 0),
        ] {
            assert_eq!(rig.set_level(Level::Standard, pct), changed, "{pct}%");
            assert_eq!((rig.app.brightness(), rig.app.dimmed()), (level(pct), level(after)), "{pct}%");
        }
        // Only SAVE does it: trying a lower level on the page doesn't.
        assert_eq!(rig.set_level(Level::Dimmed, 50), [None, dimmed(50)]);
        rig.open_brightness();
        rig.press(bar(10));
        rig.release();
        rig.tap_part(Part::Header);
        assert_eq!((rig.app.brightness(), rig.app.dimmed()), (level(100), level(50)));
    }

    /// What was saved comes back after a power cycle, from the records the taps
    /// gave. The board's own dimmed level gives way to a lower standard one.
    #[test]
    fn the_levels_survive_a_power_cycle() {
        let mut rig = Rig::new(OilTemp, None);
        let mut saved = Saved::default();
        let restarted = |saved: Saved| {
            let app = App::new(saved, AMOLED, leak_pixels());
            (app.brightness().pct(), app.dimmed().pct())
        };
        assert_eq!(restarted(saved), (60, 30));
        assert_eq!(restarted(Saved { brightness: Some(level(20)), ..saved }), (20, 20));
        for (sets, pct, after) in [(Level::Dimmed, 45, (60, 45)), (Level::Standard, 25, (25, 25)), (Level::Standard, 70, (70, 25))] {
            for setting in rig.set_level(sets, pct).into_iter().flatten() {
                saved.apply(setting);
            }
            assert_eq!(restarted(saved), after);
            assert_eq!((rig.app.brightness().pct(), rig.app.dimmed().pct()), after);
        }
    }

    /// Sideways moves reach the app for the slider's sake. On a list they do
    /// nothing: the value stays up.
    #[test]
    fn sideways_moves_leave_a_list_alone() {
        let mut rig = Rig::new(OilTemp, None);
        rig.open();
        rig.press(CENTER);
        rig.move_to((CENTER.0 + 60, CENTER.1));
        assert_eq!(rig.app.menu_selected(), Some(Active));
        assert_eq!(rig.frame().as_slice(), &[]);
    }
}
