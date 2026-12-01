//! The touch menu: a scrolling column of options hugging the left edge of the
//! round panel, over a dimmed gauge.
//!
//! The options sit between a top and a bottom limit. When there are more than
//! fit, dragging scrolls them, stopping hard when the first or last option
//! reaches its limit. Towards a limit with more of the list beyond it, the
//! options fade out.

use alloc::vec::Vec;

use crate::canvas::Canvas;
use crate::color::{self, Color};
use crate::dial::{self, CX, CY};
use crate::font::{self, Align};
use crate::gauges::GaugeKind;
use crate::geom::{Rect, Rects};
use crate::px;
use crate::raster::{self, Mask, coverage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Gauge(GaugeKind),
    Demo,
}

pub const ITEMS: [MenuItem; 5] = [
    MenuItem::Gauge(GaugeKind::Boost),
    MenuItem::Gauge(GaugeKind::OilTemp),
    MenuItem::Gauge(GaugeKind::Coolant),
    MenuItem::Gauge(GaugeKind::Tach),
    MenuItem::Demo,
];

// Sizes at the 480 px design size, scaled to the panel.
// Each option is a stadium-shaped pill running from near the panel's left edge
// to just past its label. Only the active option's pill is drawn, but every
// option's pill is exactly the area a tap selects.
const PILL_HALF_H: f32 = px(30.0);
/// Distance between the centers of neighboring options.
const PITCH: f32 = px(88.0);
/// The limits leave room for this many options, centered on the panel.
const ROWS_SHOWN: f32 = 4.0;
const VIEW_TOP: f32 = CY - ROWS_SHOWN * PITCH / 2.0;
const VIEW_BOTTOM: f32 = CY + ROWS_SHOWN * PITCH / 2.0;
/// Options fade out over this distance before a limit with more of the list
/// beyond it.
const FADE_LEN: f32 = PITCH / 2.0;
/// Each pill's rounded left end stays inside this radius, so the column
/// follows the panel's curved left edge, lined up with the dial's outer edge.
const LEFT_EDGE_R: f32 = dial::BLOCK_R_OUT;
/// Space between a pill's left end and the start of its label.
const LABEL_INSET: f32 = px(18.0);
/// How much of the gauge shows through behind the menu (0–255).
const BACKDROP_KEEP: u8 = 56;

/// The rows between the limits. Nothing of the list is drawn outside them.
fn view_rect() -> Rect {
    Rect::new(0, libm::roundf(VIEW_TOP) as i32, crate::WIDTH as i32, libm::roundf(VIEW_BOTTOM) as i32)
}

/// Dims the whole screen, ready for the menu to be drawn over it.
pub fn dim(cv: &mut Canvas) {
    let all = cv.bounds();
    cv.dim(all, BACKDROP_KEEP);
}

/// Where an option centered at height `cy` sits when it reads `label`.
struct Pill {
    /// Left and right ends.
    x0: f32,
    x1: f32,
    /// Vertical center.
    cy: f32,
    /// Where the label is drawn from.
    text_x: i32,
    baseline: i32,
}

impl Pill {
    fn new(cy: f32, label: &str) -> Self {
        // Push the left end cap (a half circle of radius PILL_HALF_H) as far
        // left as it goes while staying inside LEFT_EDGE_R. Past the curve's
        // reach, which only options scrolled mostly out of view get to, keep
        // to its end.
        let (r, dy) = (LEFT_EDGE_R - PILL_HALF_H, cy - CY);
        let x0 = CX - libm::sqrtf((r * r - dy * dy).max(0.0)) - PILL_HALF_H;
        let text_x = libm::roundf(x0 + LABEL_INSET) as i32;
        let baseline = cy as i32 + font::MENU.cap_height / 2;
        // End as far past the last letter as the first letter is from the left
        // end, but never narrower than a circle, so the shape stays a stadium.
        let ink = font::MENU.ink_rect(label, text_x, baseline, Align::Left);
        let pad = ink.x0 as f32 - x0;
        let x1 = (ink.x1 as f32 + pad).max(x0 + 2.0 * PILL_HALF_H);
        Pill { x0, x1, cy, text_x, baseline }
    }

    fn center(&self) -> (f32, f32) {
        ((self.x0 + self.x1) / 2.0, self.cy)
    }

    /// Signed distance from `(x, y)` to the pill's edge (negative inside).
    fn sdf(&self, x: f32, y: f32) -> f32 {
        let (cx, cy) = self.center();
        raster::sdf_round_rect(x, y, cx, cy, (self.x1 - self.x0) / 2.0, PILL_HALF_H, PILL_HALF_H)
    }

    /// Every pixel the pill (and so its label) can touch.
    fn bounds(&self) -> Rect {
        Rect::bounding(self.x0, self.cy - PILL_HALF_H, self.x1, self.cy + PILL_HALF_H).expand(2)
    }
}

/// The text on `item`'s pill.
fn label(item: MenuItem, demo: bool) -> &'static str {
    match item {
        MenuItem::Gauge(GaugeKind::Boost) => "BOOST",
        MenuItem::Gauge(GaugeKind::OilTemp) => "OIL TEMP",
        MenuItem::Gauge(GaugeKind::Tach) => "TACH",
        MenuItem::Gauge(GaugeKind::Coolant) => "COOLANT",
        MenuItem::Demo if demo => "DEMO: ON",
        MenuItem::Demo => "DEMO: OFF",
    }
}

/// The options' labels, each rasterized once and then reused wherever the
/// option is drawn: scrolling moves a label but never changes its shape.
#[derive(Default)]
pub struct Labels {
    /// Each label's coverage with the pen at (0, 0).
    masks: Vec<(&'static str, Mask)>,
}

impl Labels {
    pub const fn new() -> Self {
        Self { masks: Vec::new() }
    }

    /// `text`'s coverage with the pen at (0, 0), rasterized on first use.
    fn get(&mut self, text: &'static str) -> &Mask {
        let i = match self.masks.iter().position(|(t, _)| *t == text) {
            Some(i) => i,
            None => {
                self.masks.push((text, font::MENU.mask(text, 0, 0, Align::Left)));
                self.masks.len() - 1
            }
        };
        &self.masks[i].1
    }
}

/// Opacity `dist` pixels inside a limit that has `hidden` pixels of the list
/// beyond it. The fade deepens over the first FADE_LEN of scrolling, so it
/// eases in rather than popping up.
fn edge_opacity(hidden: f32, dist: f32) -> f32 {
    let strength = (hidden / FADE_LEN).min(1.0);
    let ramp = (dist / FADE_LEN).clamp(0.0, 1.0);
    1.0 - strength * (1.0 - ramp)
}

/// The menu's options and how far they are scrolled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Menu {
    items: &'static [MenuItem],
    /// How far the list is scrolled up, in pixels. At 0 the first option is
    /// at the top limit.
    scroll: f32,
}

impl Menu {
    /// The menu of [`ITEMS`], scrolled to show the `active` gauge.
    pub fn new(active: GaugeKind) -> Self {
        Self::with_items(&ITEMS, active)
    }

    /// A menu of `items`, scrolled to bring the `active` gauge's option as
    /// near the middle as the limits allow.
    pub fn with_items(items: &'static [MenuItem], active: GaugeKind) -> Self {
        let mut menu = Self { items, scroll: 0.0 };
        if let Some(i) = items.iter().position(|&it| it == MenuItem::Gauge(active)) {
            menu.center_on(i);
        }
        menu
    }

    /// Scrolls option `i` as near the middle as the limits allow.
    fn center_on(&mut self, i: usize) {
        self.scroll_to((i as f32 + 0.5) * PITCH - (VIEW_BOTTOM - VIEW_TOP) / 2.0);
    }

    fn max_scroll(&self) -> f32 {
        (self.items.len() as f32 * PITCH - (VIEW_BOTTOM - VIEW_TOP)).max(0.0)
    }

    fn scroll_to(&mut self, scroll: f32) {
        self.scroll = scroll.clamp(0.0, self.max_scroll());
    }

    /// Moves the list with a finger that moved `dy` pixels down (negative:
    /// up), stopping when the first or last option reaches its limit.
    pub fn drag(&mut self, dy: i32) {
        self.scroll_to(self.scroll - dy as f32);
    }

    fn row_y(&self, i: usize) -> f32 {
        VIEW_TOP + (i as f32 + 0.5) * PITCH - self.scroll
    }

    /// Indices of the options at least partly between the limits.
    fn in_view(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.items.len()).filter(|&i| {
            let y = self.row_y(i);
            y + PILL_HALF_H > VIEW_TOP && y - PILL_HALF_H < VIEW_BOTTOM
        })
    }

    fn pill(&self, i: usize, demo: bool) -> Pill {
        Pill::new(self.row_y(i), label(self.items[i], demo))
    }

    /// How opaque the list is at height `y`, from 0 to 1.
    fn opacity(&self, y: f32) -> f32 {
        let below = self.max_scroll() - self.scroll;
        edge_opacity(self.scroll, y - VIEW_TOP) * edge_opacity(below, VIEW_BOTTOM - y)
    }

    /// The pixel at the center of `item`'s pill, as drawn with demo mode
    /// `demo`, or `None` if that is not between the limits.
    pub fn button_center(&self, item: MenuItem, demo: bool) -> Option<(i32, i32)> {
        let i = self.items.iter().position(|&it| it == item)?;
        let (x, y) = self.pill(i, demo).center();
        (VIEW_TOP..VIEW_BOTTOM).contains(&y).then_some((x as i32, y as i32))
    }

    /// The option whose pill is under `(x, y)`, if any, on the menu as drawn
    /// with demo mode `demo`. Parts of pills beyond the limits don't count.
    pub fn hit_test(&self, x: i32, y: i32, demo: bool) -> Option<MenuItem> {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        if !(VIEW_TOP..VIEW_BOTTOM).contains(&y) {
            return None;
        }
        self.in_view().find(|&i| self.pill(i, demo).sdf(x, y) <= 0.0).map(|i| self.items[i])
    }

    /// Whether option `i` is lit, with the `active` gauge and demo mode
    /// `demo`, and the color it lights in.
    fn style(&self, i: usize, active: GaugeKind, demo: bool) -> (bool, Color) {
        match self.items[i] {
            MenuItem::Gauge(kind) => (kind == active, color::AZURE),
            MenuItem::Demo => (demo, color::GOLD),
        }
    }

    /// Every pixel option `i` draws on: its pill when lit, else its label.
    fn ink_bounds(&self, i: usize, active: GaugeKind, demo: bool) -> Rect {
        let p = self.pill(i, demo);
        let r = match self.style(i, active, demo) {
            (true, _) => p.bounds(),
            (false, _) => font::MENU.ink_rect(label(self.items[i], demo), p.text_x, p.baseline, Align::Left),
        };
        r.intersect(&view_rect())
    }

    /// What to redraw to turn `old`, on screen, into this menu (both drawn
    /// with the `active` gauge and demo mode `demo`): where each option was
    /// and where it now is. Everywhere else shows the dimmed gauge either way.
    pub fn changes(&self, old: &Menu, active: GaugeKind, demo: bool) -> Rects {
        let mut rects = Rects::EMPTY;
        for m in [old, self] {
            for i in m.in_view() {
                rects.add(m.ink_bounds(i, active, demo));
            }
        }
        rects
    }

    /// Draws the options over what is on screen (the dimmed gauge), clipped
    /// to `clips`, with the `active` gauge's option (and DEMO, when on) lit.
    /// `labels` keeps their text from one frame to the next.
    pub fn draw(&self, cv: &mut Canvas, labels: &mut Labels, active: GaugeKind, demo: bool, clips: &[Rect]) {
        for i in self.in_view() {
            let bounds = self.ink_bounds(i, active, demo);
            if !clips.iter().any(|c| c.intersects(&bounds)) {
                continue;
            }
            let (lit, accent) = self.style(i, active, demo);
            let p = self.pill(i, demo);
            let text = Placed { mask: labels.get(label(self.items[i], demo)), x: p.text_x, y: p.baseline };
            for clip in clips {
                let clip = clip.intersect(&bounds);
                if lit {
                    self.draw_pill(cv, &p, &text, accent, clip);
                } else {
                    self.draw_label(cv, &text, clip);
                }
            }
        }
    }

    /// The fade at height `y`, as a multiplier out of 256. It changes only
    /// from row to row, so it's worked out once per row.
    fn row_fade(&self) -> impl FnMut(f32) -> u32 + '_ {
        let mut row = (f32::NAN, 256);
        move |y| {
            if y != row.0 {
                row = (y, (self.opacity(y) * 256.0 + 0.5) as u32);
            }
            row.1
        }
    }

    /// An unlit option: white text.
    fn draw_label(&self, cv: &mut Canvas, text: &Placed, clip: Rect) {
        let mut fade = self.row_fade();
        cv.shade(text.rect(), clip, |x, y| {
            let a = text.at(x, y) as u32;
            (a != 0).then(|| (color::WHITE, ((a * fade(y)) >> 8) as u8))
        });
    }

    /// A lit option: the pill, with its text in black. Text and pill are
    /// blended in one pass, so where they fade out together the gauge shows
    /// through evenly rather than the pill showing through the text.
    fn draw_pill(&self, cv: &mut Canvas, p: &Pill, text: &Placed, accent: Color, clip: Rect) {
        let mut fade = self.row_fade();
        // Per row, the span the pill covers completely and the span it
        // touches at all. Only pixels between the two need its shape worked
        // out. Half-spans are measured from the end caps' centers.
        let (cap0, cap1) = (p.x0 + PILL_HALF_H, p.x1 - PILL_HALF_H);
        let half_span = |r: f32, dy: f32| if dy < r { libm::sqrtf(r * r - dy * dy) } else { f32::NEG_INFINITY };
        let mut row = (f32::NAN, (0.0, 0.0), (0.0, 0.0));
        cv.shade(p.bounds(), clip, |x, y| {
            if y != row.0 {
                let dy = (y - p.cy).abs();
                let (full, any) = (half_span(PILL_HALF_H - 0.5, dy), half_span(PILL_HALF_H + 0.5, dy));
                row = (y, (cap0 - full, cap1 + full), (cap0 - any, cap1 + any));
            }
            let (full, any) = (row.1, row.2);
            let a = if (full.0..=full.1).contains(&x) {
                255
            } else if (any.0..=any.1).contains(&x) {
                coverage(p.sdf(x, y))
            } else {
                return None;
            };
            let ink = color::blend(accent, color::BLACK, text.at(x, y));
            (a != 0).then(|| (ink, ((a as u32 * fade(y)) >> 8) as u8))
        });
    }
}

/// A cached label, placed with its pen at `(x, y)`.
struct Placed<'a> {
    mask: &'a Mask,
    x: i32,
    y: i32,
}

impl Placed<'_> {
    fn rect(&self) -> Rect {
        self.mask.rect.offset(self.x, self.y)
    }

    /// Coverage at the pixel whose center is `(x, y)`.
    fn at(&self, x: f32, y: f32) -> u8 {
        self.mask.at(x as i32 - self.x, y as i32 - self.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::SCREEN;

    /// More options than fit, to exercise scrolling.
    static LONG: [MenuItem; 7] = [
        MenuItem::Gauge(GaugeKind::Boost),
        MenuItem::Gauge(GaugeKind::OilTemp),
        MenuItem::Gauge(GaugeKind::Tach),
        MenuItem::Demo,
        MenuItem::Gauge(GaugeKind::Boost),
        MenuItem::Gauge(GaugeKind::OilTemp),
        MenuItem::Gauge(GaugeKind::Tach),
    ];

    /// No more options than fit.
    static SHORT: [MenuItem; 4] = [
        MenuItem::Gauge(GaugeKind::Boost),
        MenuItem::Gauge(GaugeKind::OilTemp),
        MenuItem::Gauge(GaugeKind::Tach),
        MenuItem::Demo,
    ];

    fn long() -> Menu {
        Menu::with_items(&LONG, GaugeKind::Boost)
    }

    /// The standard menu, scrolled to bring option `i` to the middle.
    fn showing(i: usize) -> Menu {
        let mut m = Menu::new(GaugeKind::Boost);
        m.center_on(i);
        m
    }

    #[test]
    fn hit_testing() {
        for demo in [false, true] {
            for (i, item) in ITEMS.into_iter().enumerate() {
                let m = showing(i);
                let (x, y) = m.button_center(item, demo).expect("in view");
                assert_eq!(m.hit_test(x, y, demo), Some(item));
                // The tap area is the pill: just inside either end hits, just outside misses.
                let p = m.pill(i, demo);
                let (y, x0, x1) = (p.cy as i32, p.x0 as i32, p.x1 as i32);
                assert_eq!(m.hit_test(x0 + 2, y, demo), Some(item), "{item:?} left end");
                assert_eq!(m.hit_test(x0 - 2, y, demo), None, "{item:?} past left end");
                assert_eq!(m.hit_test(x1 - 2, y, demo), Some(item), "{item:?} right end");
                assert_eq!(m.hit_test(x1 + 2, y, demo), None, "{item:?} past right end");
                // Between this option and the next.
                let gap = (p.cy + PITCH / 2.0) as i32;
                assert_eq!(m.hit_test(x, gap, demo), None, "{item:?} below");
            }
        }
        // The longer DEMO: OFF pill ends beyond DEMO: ON's.
        let demo = ITEMS.iter().position(|&it| it == MenuItem::Demo).unwrap();
        let m = showing(demo);
        let (on, off) = (m.pill(demo, true), m.pill(demo, false));
        assert!(off.x1 > on.x1 + 4.0);
        assert_eq!(m.hit_test(off.x1 as i32 - 2, off.cy as i32, false), Some(MenuItem::Demo));
        assert_eq!(m.hit_test(off.x1 as i32 - 2, off.cy as i32, true), None);
        // Above the options, and to their right.
        assert_eq!(m.hit_test(CX as i32, crate::px_i(30.0), false), None);
        assert_eq!(m.hit_test(crate::px_i(460.0), CY as i32, false), None);
    }

    #[test]
    fn a_menu_that_fits_does_not_scroll() {
        let mut m = Menu::with_items(&SHORT, GaugeKind::Tach);
        assert_eq!(m.max_scroll(), 0.0);
        m.drag(-200);
        assert_eq!(m.scroll, 0.0);
        // No fades: fully opaque right up to both limits.
        assert_eq!(m.opacity(VIEW_TOP + 0.5), 1.0);
        assert_eq!(m.opacity(VIEW_BOTTOM - 0.5), 1.0);
        for i in 0..SHORT.len() {
            let p = m.pill(i, false);
            assert!(p.cy - PILL_HALF_H >= VIEW_TOP && p.cy + PILL_HALF_H <= VIEW_BOTTOM, "option {i}");
        }
    }

    #[test]
    fn standard_menu_opens_on_the_gauge_and_scrolls_to_demo() {
        // More options than fit, so the menu scrolls.
        assert!(Menu::new(GaugeKind::Boost).max_scroll() > 0.0);
        for kind in GaugeKind::ALL {
            let mut m = Menu::new(kind);
            let (_, y) = m.button_center(MenuItem::Gauge(kind), false).expect("active gauge in view");
            assert_eq!(m.opacity(y as f32), 1.0, "{kind:?}");
            // DEMO, at the end of the list, is a drag away.
            m.drag(-10_000);
            let (_, y) = m.button_center(MenuItem::Demo, false).expect("DEMO in view");
            assert_eq!(m.opacity(y as f32), 1.0, "{kind:?}");
        }
    }

    #[test]
    fn dragging_scrolls_between_hard_limits() {
        let mut m = long();
        assert_eq!(m.scroll, 0.0);
        // Pulling down at the top goes nowhere.
        m.drag(50);
        assert_eq!(m.scroll, 0.0);
        // Pushing up follows the finger...
        m.drag(-40);
        assert_eq!(m.scroll, 40.0);
        // ...until the last option reaches the bottom limit.
        m.drag(-10_000);
        assert_eq!(m.scroll, m.max_scroll());
        let last = m.row_y(LONG.len() - 1);
        assert!((last + PITCH / 2.0 - VIEW_BOTTOM).abs() < 0.01);
        m.drag(10_000);
        assert_eq!(m.scroll, 0.0);
    }

    #[test]
    fn edges_fade_only_with_more_of_the_list_beyond() {
        let mut m = long();
        let (top, bottom) = (VIEW_TOP + 0.5, VIEW_BOTTOM - 0.5);
        // At the top: nothing above, more below.
        assert_eq!(m.opacity(top), 1.0);
        assert!(m.opacity(bottom) < 0.05);
        assert_eq!(m.opacity(CY), 1.0);
        // Scrolled a little: the top fade is coming in.
        m.drag(-(FADE_LEN / 4.0) as i32);
        assert!((0.05..0.95).contains(&m.opacity(top)), "{}", m.opacity(top));
        // In the middle: both.
        m.drag(-(PITCH as i32));
        assert!(m.opacity(top) < 0.05 && m.opacity(bottom) < 0.05);
        assert_eq!(m.opacity(CY), 1.0);
        // At the bottom: only the top.
        m.drag(-10_000);
        assert!(m.opacity(top) < 0.05);
        assert_eq!(m.opacity(bottom), 1.0);
    }

    #[test]
    fn taps_stop_at_the_limits() {
        // Scrolled so the first option is mostly above the top limit.
        let mut m = long();
        m.drag(-(PITCH / 2.0 + 10.0) as i32);
        let p = m.pill(0, false);
        assert!(p.cy < VIEW_TOP && p.cy + PILL_HALF_H > VIEW_TOP);
        let x = ((p.x0 + p.x1) / 2.0) as i32;
        assert_eq!(m.hit_test(x, VIEW_TOP as i32 + 3, false), Some(LONG[0]));
        assert_eq!(m.hit_test(x, VIEW_TOP as i32 - 3, false), None);
        // And it isn't drawn above the limit either.
        assert!(m.changes(&m, GaugeKind::Boost, false).bounds().y0 >= VIEW_TOP as i32);
    }

    #[test]
    fn opens_with_the_active_gauge_in_view() {
        // The gauges are far down this list.
        static DEEP: [MenuItem; 7] = [
            MenuItem::Demo,
            MenuItem::Demo,
            MenuItem::Demo,
            MenuItem::Demo,
            MenuItem::Gauge(GaugeKind::Boost),
            MenuItem::Gauge(GaugeKind::OilTemp),
            MenuItem::Gauge(GaugeKind::Tach),
        ];
        for (i, &item) in DEEP.iter().enumerate().skip(4) {
            let MenuItem::Gauge(kind) = item else { unreachable!() };
            let m = Menu::with_items(&DEEP, kind);
            let y = m.row_y(i);
            assert!(y - PILL_HALF_H >= VIEW_TOP && y + PILL_HALF_H <= VIEW_BOTTOM, "{kind:?} at {y}");
            assert_eq!(m.opacity(y), 1.0, "{kind:?}");
        }
        // Boost can be scrolled to the middle.
        assert_eq!(Menu::with_items(&DEEP, GaugeKind::Boost).row_y(4), CY);
    }

    #[test]
    fn pills_fit_on_the_round_panel() {
        // Every pixel of every pill drawn between the limits, at every scroll
        // position, stays well inside the panel.
        let r = crate::WIDTH.min(crate::HEIGHT) as f32 / 2.0;
        let mut m = long();
        let steps = 24;
        for step in 0..=steps {
            m.scroll = m.max_scroll() * step as f32 / steps as f32;
            for demo in [false, true] {
                for i in m.in_view() {
                    let p = m.pill(i, demo);
                    let b = p.bounds().intersect(&view_rect());
                    for y in b.y0..b.y1 {
                        for x in b.x0..b.x1 {
                            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                            if p.sdf(fx, fy) <= 0.5 {
                                let d = libm::sqrtf((fx - CX) * (fx - CX) + (fy - CY) * (fy - CY));
                                assert!(d < r - px(4.0), "option {i} at scroll {} reaches {d:.1} px", m.scroll);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn pills_hug_their_labels() {
        for demo in [false, true] {
            for (i, &item) in ITEMS.iter().enumerate() {
                let p = showing(i).pill(i, demo);
                let ink = font::MENU.ink_rect(label(item, demo), p.text_x, p.baseline, Align::Left);
                // Same gap either side of the text.
                let (before, after) = (ink.x0 as f32 - p.x0, p.x1 - ink.x1 as f32);
                assert!((before - after).abs() < 0.01, "{item:?}: {before} before, {after} after");
            }
        }
    }

    #[test]
    fn draws_only_between_the_limits() {
        // Scrolled to the middle of a long list, drawn over white: rows past
        // the limits are only dimmed.
        let mut fb = alloc::vec![color::WHITE; crate::WIDTH * crate::HEIGHT];
        let mut cv = Canvas::new(&mut fb, crate::WIDTH, crate::HEIGHT);
        let mut m = long();
        m.drag(-(PITCH * 1.5) as i32);
        dim(&mut cv);
        m.draw(&mut cv, &mut Labels::new(), GaugeKind::OilTemp, false, &[SCREEN]);
        let dimmed = color::darken(color::WHITE, BACKDROP_KEEP);
        let view = view_rect();
        for y in (0..crate::HEIGHT as i32).filter(|&y| y < view.y0 || y >= view.y1) {
            for x in 0..crate::WIDTH as i32 {
                assert_eq!(cv.get(x, y), dimmed, "({x}, {y})");
            }
        }
        // But options are drawn just inside both limits, faded.
        let row_drawn = |y: i32| (0..crate::WIDTH as i32).any(|x| cv.get(x, y) != dimmed);
        assert!(row_drawn(view.y0 + 8) && row_drawn(view.y1 - 9));
    }

    #[test]
    fn cached_labels_land_where_the_font_draws_them() {
        let (w, h) = (crate::WIDTH, crate::HEIGHT);
        let view = view_rect();
        let mut checked = Vec::new();
        // The standard menu as it opens on each gauge. Between them, these
        // show every option's label unlit and clear of the fades.
        for active in GaugeKind::ALL {
            let m = Menu::new(active);
            let draw = |labels: &mut Labels| {
                let mut fb = alloc::vec![color::BLACK; w * h];
                m.draw(&mut Canvas::new(&mut fb, w, h), labels, active, false, &[SCREEN]);
                fb
            };
            // Drawing from a warm cache gives the same as from a cold one.
            let mut labels = Labels::new();
            let cold = draw(&mut labels);
            let warm = draw(&mut labels);
            assert!(cold == warm, "{active:?}");
            // And each unlit label clear of the fades is exactly what the
            // font draws at that spot.
            for i in m.in_view() {
                let (item, p) = (m.items[i], m.pill(i, false));
                let text = label(item, false);
                let ink = font::MENU.ink_rect(text, p.text_x, p.baseline, Align::Left);
                let opaque = (ink.y0..ink.y1).all(|y| m.opacity(y as f32 + 0.5) == 1.0);
                if m.style(i, active, false).0 || ink.y0 < view.y0 || ink.y1 > view.y1 || !opaque {
                    continue;
                }
                let mut fb = alloc::vec![color::BLACK; w * h];
                let mut cv = Canvas::new(&mut fb, w, h);
                let ink = font::MENU.draw(&mut cv, text, p.text_x, p.baseline, Align::Left, color::WHITE, SCREEN);
                for y in ink.y0..ink.y1 {
                    for x in ink.x0..ink.x1 {
                        let got = warm[y as usize * w + x as usize];
                        assert_eq!(got, cv.get(x, y), "{item:?} at ({x}, {y}), opened on {active:?}");
                    }
                }
                checked.push(item);
            }
        }
        for item in ITEMS {
            assert!(checked.contains(&item), "{item:?}'s label was never checked");
        }
    }
}
