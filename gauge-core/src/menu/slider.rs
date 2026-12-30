//! The menu's BRIGHTNESS and AUTO DIM pages, one for each of the display's
//! levels. The selector is a slider: the red bar comes in from the screen's left
//! edge as on any page, but ends at the level, and a finger drags that end
//! across in steps of [`DRAG_STEP`]. Under it, − and + change the level by one
//! percent, repeating while held, and SAVE between them keeps it. BACK leaves
//! without keeping it. On a display that can burn in, a warning shows under SAVE
//! while the level risks it.
//!
//! AUTO DIM's level goes no higher than the standard one. Both pages have a
//! level at the same place, so there the bar's track stops short, where the
//! standard level's bar would end.
//!
//! [`DRAG_STEP`]: crate::brightness::DRAG_STEP

use super::{CX, CY, HEADER_Y, Header, Heading, Labels, PITCH, Selector, SELECTOR, SELECTOR_HALF_H, VIEW_TOP, baseline};
use crate::brightness::{Brightness, Level};
use crate::canvas::Canvas;
use crate::color;
use crate::font::{self, Align};
use crate::geom::{Rect, Rects};
use crate::{px, px_i};

/// Where a finger on the bar picks 0% and 100%: short of the panel's edges,
/// which a finger can't comfortably reach. The bar's end does go all the way
/// (see [`Slider::bar_end`]), so near them it runs a little ahead of the finger.
const FINGER_X0: f32 = px(30.0);
const FINGER_X1: f32 = px(450.0);
/// How far left and right of the middle − and + are, and where their share of
/// the row ends and SAVE's begins.
const STEP_X: f32 = px(145.0);
const SAVE_HALF_W: f32 = px(80.0);
/// − or + held this long repeats,
const REPEAT_AFTER_MS: u64 = 450;
/// this often.
const REPEAT_MS: u64 = 110;
/// The burn-in warning's lines, under SAVE.
const BURN_IN: [&str; 3] = ["BURN IN RISK WITH", "LONG TERM USE AT THIS", "BRIGHTNESS LEVEL"];
/// Space between SAVE and the warning, and between its lines.
const BURN_IN_GAP: i32 = px_i(24.0);
const LINE_GAP: i32 = px_i(9.0);

/// What a finger on the page lands on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// BACK, which takes everything above the list on the other pages.
    Header,
    /// The slider, all the way across.
    Bar,
    /// −
    Less,
    Save,
    /// +
    More,
}

/// The page as shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slider {
    /// Which of the display's levels it sets.
    sets: Level,
    level: Brightness,
    /// The highest level it goes to.
    max: Brightness,
    /// The display can burn in.
    burns_in: bool,
    /// What the finger on the screen has hold of: the bar, − or +.
    held: Option<Part>,
    /// When − or +, while held, steps again.
    next_ms: u64,
}

/// The bar's row, all the way across the panel.
fn band() -> Rect {
    Rect::bounding(0.0, CY - SELECTOR_HALF_H, crate::WIDTH as f32, CY + SELECTOR_HALF_H)
}

/// Every pixel the level draws on.
fn number_rect(level: Brightness) -> Rect {
    font::MENU.ink_rect(level.label(), CX as i32, baseline(CY), Align::Center)
}

/// The row under the bar, and what each part of it says.
const ROW: [(Part, &str); 3] = [(Part::Less, "\u{2212}"), (Part::Save, "SAVE"), (Part::More, "+")];

/// Every pixel `text`, `part`'s, draws on.
fn row_rect(part: Part, text: &str) -> Rect {
    font::MENU.ink_rect(text, part.center().0, baseline(CY + PITCH), Align::Center)
}

/// The baseline of line `i` of the burn-in warning.
fn warning_baseline(i: usize) -> i32 {
    let cap = font::TICK.cap_height;
    baseline(CY + PITCH) + BURN_IN_GAP + cap + i as i32 * (cap + LINE_GAP)
}

fn warning_rect() -> Rect {
    (0..BURN_IN.len()).map(|i| font::TICK.ink_rect(BURN_IN[i], CX as i32, warning_baseline(i), Align::Center)).fold(Rect::EMPTY, |a, b| a.union(&b))
}

impl Part {
    /// The pixel at the middle of it.
    pub fn center(self) -> (i32, i32) {
        let (x, y) = match self {
            Part::Header => (CX, HEADER_Y),
            Part::Bar => (CX, CY),
            Part::Less => (CX - STEP_X, CY + PITCH),
            Part::Save => (CX, CY + PITCH),
            Part::More => (CX + STEP_X, CY + PITCH),
        };
        (x as i32, y as i32)
    }
}

impl Slider {
    /// The page that sets `sets`, opened at `level` and going no higher than
    /// `max`, on a display that can burn in or can't.
    pub fn new(sets: Level, level: Brightness, max: Brightness, burns_in: bool) -> Self {
        Self { sets, level: level.min(max), max, burns_in, held: None, next_ms: 0 }
    }

    /// Which of the display's levels it sets.
    pub fn sets(&self) -> Level {
        self.sets
    }

    /// The level it shows.
    pub fn level(&self) -> Brightness {
        self.level
    }

    /// The pixel on the bar where a finger picks `level`.
    pub fn bar_at(level: Brightness) -> (i32, i32) {
        ((FINGER_X0 + (FINGER_X1 - FINGER_X0) * level.pct() as f32 / 100.0) as i32, CY as i32)
    }

    /// What a finger at `(x, y)` is on, if anything.
    pub fn hit_test(x: i32, y: i32) -> Option<Part> {
        let (dx, y) = (x as f32 + 0.5 - CX, y as f32 + 0.5);
        if y < VIEW_TOP {
            return Some(Part::Header);
        }
        match libm::floorf((y - CY) / PITCH + 0.5) as i32 {
            0 => Some(Part::Bar),
            1 if dx < -SAVE_HALF_W => Some(Part::Less),
            1 if dx > SAVE_HALF_W => Some(Part::More),
            1 => Some(Part::Save),
            _ => None,
        }
    }

    /// The level a finger at `x` on the bar picks: past `max`, that.
    fn dragged_from(&self, x: i32) -> Brightness {
        Brightness::dragged_to((x as f32 + 0.5 - FINGER_X0) / (FINGER_X1 - FINGER_X0)).min(self.max)
    }

    /// Changes the level as `part`, − or +, does.
    fn step(&mut self, part: Part) {
        self.level = self.level.nudged(if part == Part::Less { -1 } else { 1 }).min(self.max);
    }

    /// Where the slanted end of a bar at `level` crosses its middle. At 0% all
    /// of that end is off the screen's left edge, so the bar is empty, and at
    /// 100% off its right edge, so it is full.
    fn bar_end(level: Brightness) -> f32 {
        let end = Selector::ending(0.0);
        let (empty, full) = (-end.x1, crate::WIDTH as f32 - end.straight_to());
        empty + (full - empty) * level.pct() as f32 / 100.0
    }

    /// The bar: the selector, ending at the level.
    fn bar(&self) -> Selector {
        Selector::ending(Self::bar_end(self.level))
    }

    /// The track the bar runs along, the shape of the longest bar.
    fn track(&self) -> Selector {
        Selector::ending(Self::bar_end(self.max))
    }

    /// A finger touched down at `(x, y)`: the bar's end jumps to it, or − or +
    /// steps. SAVE and BACK wait for the tap.
    pub fn press(&mut self, x: i32, y: i32, now_ms: u64) {
        self.held = Self::hit_test(x, y).filter(|p| !matches!(p, Part::Header | Part::Save));
        match self.held {
            Some(Part::Bar) => self.level = self.dragged_from(x),
            Some(part) => {
                self.step(part);
                self.next_ms = now_ms + REPEAT_AFTER_MS;
            }
            None => {}
        }
    }

    /// The finger moved to `(x, y)`. The bar follows it even off its row, but
    /// − or + stops once it slides off.
    pub fn drag(&mut self, x: i32, y: i32) {
        match self.held {
            Some(Part::Bar) => self.level = self.dragged_from(x),
            Some(part) if Self::hit_test(x, y) != Some(part) => self.held = None,
            _ => {}
        }
    }

    /// The finger lifted.
    pub fn release(&mut self) {
        self.held = None;
    }

    /// Repeats − or + while a finger holds it.
    pub fn tick(&mut self, now_ms: u64) {
        while let Some(part @ (Part::Less | Part::More)) = self.held
            && now_ms >= self.next_ms
        {
            self.step(part);
            self.next_ms += REPEAT_MS;
        }
    }

    /// Whether the burn-in warning shows.
    fn warns(&self) -> bool {
        self.burns_in && self.level.risks_burn_in()
    }

    /// Everywhere the page draws.
    pub fn drawn(&self) -> Rects {
        let mut rects = Rects::EMPTY;
        rects.add(Heading::new(Header::Back).rect());
        rects.add(band());
        for (part, text) in ROW {
            rects.add(row_rect(part, text));
        }
        if self.warns() {
            rects.add(warning_rect());
        }
        rects
    }

    /// What to redraw to turn `old`, the same page on screen, into this.
    pub fn changes(&self, old: &Slider) -> Rects {
        let mut rects = Rects::EMPTY;
        if old.level != self.level {
            // Between the bar's old and new ends, and the level.
            let (a, b) = (old.bar(), self.bar());
            let (x0, x1) = (a.straight_to().min(b.straight_to()), a.x1.max(b.x1));
            rects.add(Rect::bounding(x0, CY - SELECTOR_HALF_H, x1, CY + SELECTOR_HALF_H).expand(1).intersect(&band()));
            rects.add(number_rect(old.level));
            rects.add(number_rect(self.level));
        }
        for (part, text) in ROW {
            if (old.held == Some(part)) != (self.held == Some(part)) {
                rects.add(row_rect(part, text));
            }
        }
        if old.warns() != self.warns() {
            rects.add(warning_rect());
        }
        rects
    }

    /// Draws the page over the backdrop, clipped to `clips`.
    pub fn draw(&self, cv: &mut Canvas, labels: &mut Labels, clips: &[Rect]) {
        let bar = self.bar();
        let number = font::MENU.mask(self.level.label(), CX as i32, baseline(CY), Align::Center);
        // The track starts where the bar's end does, or its grey would show
        // through along the bar's soft top and bottom edges. A bar as long as
        // the track hides it, so there it isn't drawn at all, or its grey would
        // show along the slanted end they share.
        let track = self.track();
        let past_bar = if self.level < self.max { Rect { x0: libm::floorf(bar.straight_to()) as i32, ..band() } } else { Rect::EMPTY };
        for &clip in clips {
            cv.shade(past_bar, clip, |x, y| {
                let a = track.covers(x, y);
                (a != 0).then_some((color::TRACK_GREY, a))
            });
            bar.draw(cv, clip);
            // The level: white, but black where the bar is under it.
            cv.shade(number.rect, clip, |x, y| {
                let a = number.at(x as i32, y as i32);
                (a != 0).then(|| (color::blend(color::WHITE, color::BLACK, bar.covers(x, y)), a))
            });
            for (part, text) in ROW {
                let c = if self.held == Some(part) { SELECTOR } else { color::WHITE };
                font::MENU.draw(cv, text, part.center().0, baseline(CY + PITCH), Align::Center, c, clip);
            }
            if self.warns() {
                for (i, line) in BURN_IN.iter().enumerate() {
                    font::TICK.draw(cv, line, CX as i32, warning_baseline(i), Align::Center, color::WHITE, clip);
                }
            }
        }
        Heading::new(Header::Back).draw(cv, labels, clips);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brightness::level;
    use crate::canvas::first_diff;
    use crate::raster::coverage;
    use crate::color::Color;
    use crate::geom::SCREEN;
    use crate::{HEIGHT, WIDTH};
    use alloc::vec;
    use alloc::vec::Vec;

    fn at(pct: u8) -> Slider {
        Slider::new(Level::Standard, level(pct), Brightness::FULL, true)
    }

    /// The AUTO DIM page at `pct`, under a standard level of `max`.
    fn dim_at(pct: u8, max: u8) -> Slider {
        Slider::new(Level::Dimmed, level(pct), level(max), true)
    }

    /// `s` drawn in one go, over a plain backdrop.
    fn drawn(s: &Slider) -> Vec<Color> {
        let mut fb = vec![BACK; WIDTH * HEIGHT];
        s.draw(&mut Canvas::new(&mut fb, WIDTH, HEIGHT), &mut Labels::new(), &[SCREEN]);
        fb
    }
    const BACK: Color = color::rgb(0x10, 0x20, 0x18);

    fn save_rect() -> Rect {
        row_rect(Part::Save, "SAVE")
    }

    fn count(fb: &[Color], r: Rect, c: Color) -> usize {
        (r.y0..r.y1).flat_map(|y| (r.x0..r.x1).map(move |x| (x, y))).filter(|&(x, y)| fb[y as usize * WIDTH + x as usize] == c).count()
    }

    #[test]
    fn each_part_is_where_a_finger_finds_it() {
        for part in [Part::Header, Part::Bar, Part::Less, Part::Save, Part::More] {
            let (x, y) = part.center();
            assert_eq!(Slider::hit_test(x, y), Some(part));
            // A fingertip either way still hits it.
            for (dx, dy) in [(px_i(25.0), 0), (-px_i(25.0), 0), (0, px_i(30.0)), (0, -px_i(30.0))] {
                assert_eq!(Slider::hit_test(x + dx, y + dy), Some(part), "{part:?} {dx} {dy}");
            }
        }
        // The bar goes right across, and nothing is above it or below SAVE.
        let row = CY as i32;
        assert_eq!([0, WIDTH as i32 - 1].map(|x| Slider::hit_test(x, row)), [Some(Part::Bar); 2]);
        assert_eq!([px_i(-100.0), px_i(120.0)].map(|dy| Slider::hit_test(CX as i32, row + dy)), [None; 2]);
    }

    /// The bar's end follows the finger in steps of 5%, from wherever on the
    /// bar it touches, and a finger dragging it may leave the bar's row.
    #[test]
    fn a_finger_on_the_bar_drags_it_in_steps_of_five() {
        let mut s = at(63);
        let (x, y) = Slider::bar_at(level(70));
        s.press(x, y, 0);
        assert_eq!(s.level(), level(70), "at once");
        let mut seen = vec![];
        for x in x..=Slider::bar_at(level(90)).0 {
            s.drag(x, y + px_i(150.0));
            seen.push(s.level().pct());
        }
        seen.dedup();
        assert_eq!(seen, [70, 75, 80, 85, 90]);
        s.drag(0, y);
        assert_eq!(s.level(), level(0));
        s.drag(WIDTH as i32 - 1, y);
        assert_eq!(s.level(), level(100));
        s.release();
        s.drag(x, y);
        assert_eq!(s.level(), level(100), "let go");
    }

    /// Only a finger that touched down on the bar drags it.
    #[test]
    fn a_finger_from_elsewhere_leaves_the_bar_alone() {
        for from in [Part::Header, Part::Save] {
            let mut s = at(60);
            let (x, y) = from.center();
            s.press(x, y, 0);
            let (x, y) = Slider::bar_at(level(20));
            s.drag(x, y);
            assert_eq!(s.level(), level(60), "{from:?}");
        }
    }

    #[test]
    fn the_signs_step_by_one_and_repeat_while_held() {
        for (part, step) in [(Part::Less, -1i32), (Part::More, 1)] {
            let mut s = at(60);
            let after = |n: i32| level((60 + n * step) as u8);
            let (x, y) = part.center();
            s.press(x, y, 1_000);
            assert_eq!(s.level(), after(1), "at once");
            s.tick(1_000 + REPEAT_AFTER_MS - 1);
            assert_eq!(s.level(), after(1));
            s.tick(1_000 + REPEAT_AFTER_MS);
            assert_eq!(s.level(), after(2));
            // Frames needn't land on the repeats: none is lost.
            s.tick(1_000 + REPEAT_AFTER_MS + 3 * REPEAT_MS + 5);
            assert_eq!(s.level(), after(5));
            s.release();
            s.tick(9_000);
            assert_eq!(s.level(), after(5), "let go");
        }
    }

    #[test]
    fn sliding_off_a_sign_stops_it() {
        let mut s = at(60);
        let (x, y) = Part::More.center();
        s.press(x, y, 0);
        s.drag(x - 5, y + 5);
        s.tick(REPEAT_AFTER_MS);
        assert_eq!(s.level(), level(62), "still on it");
        let (x, y) = Part::Save.center();
        s.drag(x, y);
        s.tick(5_000);
        assert_eq!(s.level(), level(62));
    }

    /// The bar is the selector's red up to the level and the dials' track grey
    /// past it: all grey at 0%, all red at 100%, and longer with every percent.
    /// The level reads on both: black on the red, white on the grey.
    #[test]
    fn the_bar_is_empty_at_nothing_and_full_at_a_hundred() {
        // Its red above and below the level's row, where nothing is written.
        let clear = px_i(12.0);
        let (above, below) = (Rect { y1: CY as i32 - clear, ..band() }, Rect { y0: CY as i32 + clear, ..band() });
        let red: Vec<usize> = (0..=100).map(|pct| drawn(&at(pct))).map(|fb| count(&fb, above, SELECTOR) + count(&fb, below, SELECTOR)).collect();
        assert_eq!(red[0], 0);
        assert!(red.is_sorted_by(|a, b| a < b), "{red:?}");
        // Not a trace of the other color at either end, in the corners or
        // along the edges.
        let blank = vec![BACK; WIDTH * HEIGHT];
        for (pct, c) in [(0, color::TRACK_GREY), (100, SELECTOR)] {
            let mut plain = blank.clone();
            Canvas::new(&mut plain, WIDTH, HEIGHT).shade(band(), SCREEN, |_, y| Some((c, coverage((y - CY).abs() - SELECTOR_HALF_H))));
            let (fb, number) = (drawn(&at(pct)), number_rect(level(pct)));
            for y in band().y0..band().y1 {
                for x in 0..WIDTH as i32 {
                    let i = y as usize * WIDTH + x as usize;
                    assert!(number.contains(x, y) || fb[i] == plain[i], "{pct}%: ({x}, {y})");
                }
            }
        }
        // A finger needn't reach the panel's edge for either, yet the bar's
        // end, as far as it shows, is never further from it than a fingertip.
        assert_eq!([30.0, 450.0].map(|x| at(50).dragged_from(px_i(x))), [level(0), level(100)]);
        for pct in 0..=100 {
            let end = Slider::bar_end(level(pct)).clamp(0.0, WIDTH as f32);
            assert!((Slider::bar_at(level(pct)).0 as f32 - end).abs() <= px(50.0), "{pct}%: ends at {end}");
        }
        let number = Rect::new(px_i(200.0), CY as i32 - px_i(12.0), px_i(280.0), CY as i32 + px_i(12.0));
        for (pct, ink, other) in [(5, color::WHITE, color::BLACK), (95, color::BLACK, color::WHITE)] {
            let fb = drawn(&at(pct));
            assert!(count(&fb, number, ink) > 100, "{pct}%");
            assert_eq!(count(&fb, number, other), 0, "{pct}%");
        }
    }

    /// Under a standard level of 62%, AUTO DIM stops there, whether dragged
    /// (on past the last step of 5%), stepped or opened above it.
    #[test]
    fn auto_dim_goes_no_higher_than_the_standard_level() {
        let mut s = dim_at(30, 62);
        let (x, y) = Slider::bar_at(level(55));
        s.press(x, y, 0);
        let mut seen = vec![];
        for x in x..WIDTH as i32 {
            s.drag(x, y);
            seen.push(s.level().pct());
        }
        seen.dedup();
        assert_eq!(seen, [55, 60, 62]);
        s.drag(Slider::bar_at(level(60)).0, y);
        s.release();
        let (x, y) = Part::More.center();
        s.press(x, y, 0);
        s.tick(5_000);
        assert_eq!(s.level(), level(62));
        assert_eq!(dim_at(80, 62).level(), level(62));
        // With the standard level at 0% there is only 0%.
        let mut s = dim_at(0, 0);
        s.press(x, y, 0);
        s.press(WIDTH as i32 - 1, CY as i32, 0);
        assert_eq!(s.level(), level(0));
    }

    /// AUTO DIM's track ends where the standard level's bar does, with the
    /// backdrop past it, so a bar at that level fills it exactly.
    #[test]
    fn auto_dims_track_ends_at_the_standard_level() {
        for max in [1, 35, 62, 99] {
            // As the standard level's own page has it, with nothing left of
            // its track: the same bar, and no grey anywhere.
            let (full, own) = (drawn(&dim_at(max, max)), drawn(&at(max)));
            let end = Selector::ending(Slider::bar_end(level(max)));
            let number = number_rect(level(max));
            for y in band().y0..band().y1 {
                for x in 0..WIDTH as i32 {
                    let i = y as usize * WIDTH + x as usize;
                    let a = end.covers(x as f32 + 0.5, y as f32 + 0.5);
                    if a == 0 && !number.contains(x, y) {
                        assert_eq!(full[i], BACK, "{max}%: ({x}, {y})");
                    } else if a == 255 {
                        assert_eq!(full[i], own[i], "{max}%: ({x}, {y})");
                    }
                }
            }
            assert_eq!(count(&full, band(), color::TRACK_GREY), 0, "{max}%");
        }
        // Below it, the track runs on from the bar to that end and stops.
        let fb = drawn(&dim_at(30, 62));
        let (bar, track) = (dim_at(30, 62).bar(), dim_at(30, 62).track());
        let row = band().y0 + px_i(6.0);
        let at = |x: f32| fb[row as usize * WIDTH + x as usize];
        assert_eq!([at(bar.straight_to() - 2.0), at(bar.x1 + 2.0), at(track.straight_to() - 2.0), at(track.x1 + 2.0)], [SELECTOR, color::TRACK_GREY, color::TRACK_GREY, BACK]);
    }

    /// Only on a display that can burn in, above 60%.
    #[test]
    fn the_burn_in_warning_shows_where_it_applies() {
        let below_save = Rect::new(0, save_rect().y1 + 1, WIDTH as i32, HEIGHT as i32);
        for pct in [0, 60, 61, 100] {
            let fb = drawn(&at(pct));
            assert_eq!(count(&fb, below_save, color::WHITE) > 100, pct > 60, "{pct}%");
            let lcd = drawn(&Slider { burns_in: false, ..at(pct) });
            assert_eq!(count(&lcd, below_save, BACK) as i32, below_save.width() * below_save.height(), "{pct}% on an LCD");
        }
        // Round letters reach a pixel past the capitals' height.
        assert!((warning_rect().y0 - save_rect().y1 - px_i(24.0)).abs() <= 2);
    }

    /// Nothing the page writes touches anything else on it, or leaves the
    /// round screen.
    #[test]
    fn everything_has_its_own_space() {
        let s = at(100);
        let bar = band();
        let items = [
            ("BACK", Heading::new(Header::Back).rect()),
            ("the bar", bar),
            ("−", row_rect(Part::Less, ROW[0].1)),
            ("SAVE", save_rect()),
            ("+", row_rect(Part::More, ROW[2].1)),
            ("the warning", warning_rect()),
        ];
        for (i, (a, ra)) in items.iter().enumerate() {
            assert!(!ra.is_empty(), "{a}");
            for (b, rb) in &items[i + 1..] {
                assert!(!ra.expand(px_i(4.0)).intersects(rb), "{a} {ra:?} and {b} {rb:?}");
            }
            if *a != "the bar" {
                for (x, y) in [(ra.x0, ra.y0), (ra.x1, ra.y0), (ra.x0, ra.y1), (ra.x1, ra.y1)] {
                    let r = libm::hypotf(x as f32 - CX, y as f32 - CY);
                    assert!(r < CX - px(10.0), "{a}: {r} from the middle");
                }
            }
        }
        let number = number_rect(s.level());
        assert_eq!(number.intersect(&bar), number, "the level is on the bar");
        assert_eq!((save_rect().x0 + save_rect().x1) / 2, (warning_rect().x0 + warning_rect().x1) / 2, "the warning is centered under SAVE");
    }

    /// However it got there, the page is what drawing it in one go gives, and
    /// a step redraws only what it changes.
    #[test]
    fn changes_redraw_exactly() {
        let back = vec![BACK; WIDTH * HEIGHT];
        let mut labels = Labels::new();
        // AUTO DIM too: up to its limit, where its track goes, and back.
        let mut fb = drawn(&dim_at(30, 62));
        let mut old = dim_at(30, 62);
        for (pct, held) in [(31, Part::More), (60, Part::Bar), (62, Part::Bar), (61, Part::Less), (62, Part::More), (0, Part::Bar)] {
            let new = Slider { held: Some(held), ..dim_at(pct, 62) };
            let dirty = new.changes(&old);
            let mut cv = Canvas::new(&mut fb, WIDTH, HEIGHT);
            for &r in dirty.as_slice() {
                cv.copy_rect_from(&back, r);
            }
            new.draw(&mut cv, &mut labels, dirty.as_slice());
            assert_eq!(first_diff(&fb, &drawn(&new)), None, "AUTO DIM at {pct}%");
            old = new;
        }
        let mut fb = drawn(&at(60));
        let mut old = at(60);
        for (pct, held) in [(61, Part::More), (62, Part::More), (65, Part::Bar), (80, Part::Bar), (85, Part::Bar), (84, Part::Less), (0, Part::Bar), (100, Part::Bar), (99, Part::Less), (60, Part::Bar), (9, Part::Bar), (10, Part::Bar)] {
            let new = Slider { held: Some(held), ..at(pct) };
            let dirty = new.changes(&old);
            let mut cv = Canvas::new(&mut fb, WIDTH, HEIGHT);
            for &r in dirty.as_slice() {
                cv.copy_rect_from(&back, r);
            }
            new.draw(&mut cv, &mut labels, dirty.as_slice());
            assert_eq!(first_diff(&fb, &drawn(&new)), None, "{pct}%");
            assert!(!dirty.is_empty() && !dirty.as_slice().iter().any(|r| r.intersects(&Heading::new(Header::Back).rect()) || r.intersects(&save_rect())), "{pct}%: {dirty:?}");
            old = new;
        }
        assert_eq!(old.changes(&old), Rects::EMPTY);
        // `drawn` covers all of it.
        for s in [at(0), at(70), at(100), dim_at(30, 62), dim_at(62, 62)] {
            let fb = drawn(&s);
            for (i, p) in fb.iter().enumerate() {
                let (x, y) = ((i % WIDTH) as i32, (i / WIDTH) as i32);
                assert!(*p == BACK || s.drawn().as_slice().iter().any(|r| r.contains(x, y)), "({x}, {y})");
            }
        }
    }
}
