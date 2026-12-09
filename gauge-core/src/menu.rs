//! The touch menu: pages of options, each a scrolling column hugging the left
//! edge of the round panel, over a dimmed gauge.
//!
//! A page's options pick a gauge, toggle a setting, or open another page.
//! Pages opened from another one show a fixed BACK header at the top and start
//! their list one row lower. A setting's row shows its value at the right,
//! following the panel's curved right edge but never starting left of the
//! middle; a value too long for that fades out towards the edge.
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
use crate::raster::{self, Mask, coverage, sdf_segment};

/// What an option does when tapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    /// Shows this gauge and closes the menu.
    Gauge(GaugeKind),
    /// Turns demo mode on or off.
    Demo,
    /// Makes this the hot swap gauge (or none) and goes back to the page
    /// underneath.
    HotSwap(Option<GaugeKind>),
    /// Opens a page over this one.
    Open(&'static Page),
    /// The fixed header's button, back to the page underneath. Pages don't
    /// list it: every page opened from another one shows it.
    Back,
}

/// A page of the menu.
pub struct Page {
    /// The text on the option that opens this page.
    pub label: &'static str,
    pub rows: &'static [MenuItem],
}

/// Pages are told apart by identity: two pages with the same options are
/// still different pages.
impl PartialEq for Page {
    fn eq(&self, other: &Self) -> bool {
        core::ptr::eq(self, other)
    }
}

impl Eq for Page {}

impl core::fmt::Debug for Page {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Page({})", self.label)
    }
}

/// What the menu shows lit, and the values its rows show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    /// The active gauge, lit on the main page.
    pub active: GaugeKind,
    /// The gauge a double tap swaps to, if one is chosen.
    pub hot_swap: Option<GaugeKind>,
    pub demo: bool,
}

/// The page the menu opens on.
pub static MAIN: Page = Page {
    label: "MENU",
    rows: &[
        MenuItem::Gauge(GaugeKind::Boost),
        MenuItem::Gauge(GaugeKind::OilTemp),
        MenuItem::Gauge(GaugeKind::Coolant),
        MenuItem::Gauge(GaugeKind::Tach),
        MenuItem::Open(&SETTINGS),
    ],
};

pub static SETTINGS: Page = Page { label: "SETTINGS", rows: &[MenuItem::Demo, MenuItem::Open(&HOT_SWAP)] };

/// The choices for the gauge a double tap swaps to.
pub static HOT_SWAP: Page = Page {
    label: "HOT SWAP",
    rows: &[
        MenuItem::HotSwap(None),
        MenuItem::HotSwap(Some(GaugeKind::Boost)),
        MenuItem::HotSwap(Some(GaugeKind::OilTemp)),
        MenuItem::HotSwap(Some(GaugeKind::Coolant)),
        MenuItem::HotSwap(Some(GaugeKind::Tach)),
    ],
};

// Sizes at the 480 px design size, scaled to the panel.
// Each option is a stadium-shaped pill running from near the panel's left edge
// to just past its label. Only the active option's pill is drawn. A tap selects
// an option anywhere in its row's full height, from the screen's left edge to
// the right end of its pill, so there is no dead space between options.
const PILL_HALF_H: f32 = px(30.0);
/// Distance between the centers of neighboring options.
const PITCH: f32 = px(70.0);
/// The limits leave room for this many options, centered on the panel.
const ROWS_SHOWN: f32 = 5.0;
const VIEW_TOP: f32 = CY - ROWS_SHOWN * PITCH / 2.0;
const VIEW_BOTTOM: f32 = CY + ROWS_SHOWN * PITCH / 2.0;
/// On a page opened from another, the top row's place holds the BACK header
/// and the list starts below it.
const CHILD_VIEW_TOP: f32 = VIEW_TOP + PITCH;
/// The middle of the BACK header.
const HEADER_Y: f32 = VIEW_TOP + PITCH / 2.0;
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
/// A selected option's pill, and a chosen gauge's name: darker than the
/// dial's warning red, which stays the brightest red on screen.
const SELECTED: Color = color::rgb(0xC7, 0x17, 0x17);
/// Half the stroke of the BACK header's chevron, to match the MENU letters.
const CHEVRON_HALF_W: f32 = px(2.75);
/// Space between the chevron and BACK.
const CHEVRON_GAP: f32 = px(8.0);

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

/// The left end of an option's pill centered at height `cy`: its left end cap
/// (a half circle of radius PILL_HALF_H) pushed as far left as it goes while
/// staying inside LEFT_EDGE_R. Past the curve's reach, which only options
/// scrolled mostly out of view get to, it keeps to its end.
fn left_end(cy: f32) -> f32 {
    let (r, dy) = (LEFT_EDGE_R - PILL_HALF_H, cy - CY);
    CX - libm::sqrtf((r * r - dy * dy).max(0.0)) - PILL_HALF_H
}

impl Pill {
    fn new(cy: f32, label: &str) -> Self {
        let x0 = left_end(cy);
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

/// Where a row centered at height `cy` shows its value: right-aligned to
/// `right`, which mirrors where labels start on the left, but never starting
/// left of the middle of the panel. A value too long for that starts at the
/// middle and fades out towards `right`, where it is cut off.
struct Value {
    /// Where the text is drawn from.
    text_x: i32,
    baseline: i32,
    /// The right limit.
    right: f32,
    /// How far the text would run past `right`; 0 when it fits.
    overflow: f32,
    /// Every pixel the value draws on: its ink, cut off at `right`.
    rect: Rect,
}

impl Value {
    fn new(cy: f32, text: &str) -> Self {
        let right = 2.0 * CX - (left_end(cy) + LABEL_INSET);
        let baseline = cy as i32 + font::MENU.cap_height / 2;
        let ink = font::MENU.ink_rect(text, 0, baseline, Align::Left);
        let (start, end) = (libm::roundf(CX) as i32, libm::roundf(right) as i32);
        let (text_x, overflow) = if end - ink.width() >= start {
            (end - ink.x1, 0.0)
        } else {
            let text_x = start - ink.x0;
            (text_x, (text_x + ink.x1) as f32 - right)
        };
        let ink = ink.offset(text_x, 0);
        let rect = Rect::new(ink.x0, ink.y0, ink.x1.min(end), ink.y1);
        Value { text_x, baseline, right, overflow, rect }
    }

    /// How opaque the value is at `x`, from 0 to 1: the list's fade towards a
    /// limit, here the right one, deepening with the overflow.
    fn opacity(&self, x: f32) -> f32 {
        edge_opacity(self.overflow, self.right - x)
    }
}

/// The BACK header: a left-pointing chevron, then `BACK`, centered on the
/// panel in the top row's place. It doesn't scroll or fade.
struct Header {
    /// The x of the chevron's tip and of its arms' ends.
    tip_x: f32,
    arm_x: f32,
    /// The chevron's vertical middle, and how far its arms reach above and
    /// below it.
    mid_y: f32,
    reach: f32,
    /// Where `BACK` is drawn from.
    text_x: i32,
    baseline: i32,
}

impl Header {
    fn new() -> Self {
        let cap = font::MENU.cap_height;
        let baseline = HEADER_Y as i32 + cap / 2;
        // As tall as the capitals, with arms at 45°.
        let mid_y = baseline as f32 - cap as f32 / 2.0;
        let reach = cap as f32 / 2.0 - CHEVRON_HALF_W;
        let chevron_w = reach + 2.0 * CHEVRON_HALF_W;
        let text = font::MENU.ink_rect(label(MenuItem::Back), 0, baseline, Align::Left);
        let left = CX - (chevron_w + CHEVRON_GAP + text.width() as f32) / 2.0;
        let tip_x = left + CHEVRON_HALF_W;
        let text_x = libm::roundf(left + chevron_w + CHEVRON_GAP) as i32 - text.x0;
        Header { tip_x, arm_x: tip_x + reach, mid_y, reach, text_x, baseline }
    }

    /// Signed distance from `(x, y)` to the chevron's edge (negative inside).
    fn chevron_sdf(&self, x: f32, y: f32) -> f32 {
        let up = sdf_segment(x, y, self.tip_x, self.mid_y, self.arm_x, self.mid_y - self.reach, CHEVRON_HALF_W);
        let down = sdf_segment(x, y, self.tip_x, self.mid_y, self.arm_x, self.mid_y + self.reach, CHEVRON_HALF_W);
        up.min(down)
    }

    /// Every pixel the chevron can touch.
    fn chevron_rect(&self) -> Rect {
        let (r, h) = (self.reach + CHEVRON_HALF_W, CHEVRON_HALF_W);
        Rect::bounding(self.tip_x - h, self.mid_y - r, self.arm_x + h, self.mid_y + r).expand(1)
    }

    /// Every pixel the header draws on.
    fn rect(&self) -> Rect {
        let text = font::MENU.ink_rect(label(MenuItem::Back), self.text_x, self.baseline, Align::Left);
        self.chevron_rect().union(&text)
    }
}

/// A gauge's name, as the menu writes it.
fn gauge_name(kind: GaugeKind) -> &'static str {
    match kind {
        GaugeKind::Boost => "BOOST",
        GaugeKind::OilTemp => "OIL TEMP",
        GaugeKind::Tach => "TACH",
        GaugeKind::Coolant => "COOLANT",
    }
}

/// The text on `item`'s pill.
fn label(item: MenuItem) -> &'static str {
    match item {
        MenuItem::Gauge(kind) | MenuItem::HotSwap(Some(kind)) => gauge_name(kind),
        MenuItem::HotSwap(None) => "NONE",
        MenuItem::Demo => "DEMO",
        MenuItem::Open(page) => page.label,
        MenuItem::Back => "BACK",
    }
}

/// The value `item`'s row shows at the right, and its color, if it shows
/// one: a setting that is on or chosen is colored, one that isn't is white.
fn value(item: MenuItem, state: &State) -> Option<(&'static str, Color)> {
    match item {
        MenuItem::Demo if state.demo => Some(("ON", color::GOLD)),
        MenuItem::Demo => Some(("OFF", color::WHITE)),
        MenuItem::Open(page) if *page == HOT_SWAP => Some(match state.hot_swap {
            Some(kind) => (gauge_name(kind), SELECTED),
            None => ("NONE", color::WHITE),
        }),
        _ => None,
    }
}

/// Whether `item` is lit (drawn as a filled pill) in `state`.
fn lit(item: MenuItem, state: &State) -> bool {
    match item {
        MenuItem::Gauge(kind) => kind == state.active,
        MenuItem::HotSwap(kind) => kind == state.hot_swap,
        MenuItem::Demo | MenuItem::Open(_) | MenuItem::Back => false,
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

/// One page of the menu as shown: its options and how far they are scrolled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Menu {
    page: &'static Page,
    /// Opened from another page, so it shows the BACK header.
    back: bool,
    /// How far the list is scrolled up, in pixels. At 0 the first option is
    /// at the top limit.
    scroll: f32,
}

impl Menu {
    /// `page` as the first the menu shows: no BACK header.
    pub fn root(page: &'static Page, state: &State) -> Self {
        Self::new(page, state, false)
    }

    /// `page` opened from another: the BACK header, and the list below it.
    pub fn child(page: &'static Page, state: &State) -> Self {
        Self::new(page, state, true)
    }

    /// Scrolled to bring the option lit in `state`, if the page has one, as
    /// near the middle as the limits allow; otherwise at the top.
    fn new(page: &'static Page, state: &State, back: bool) -> Self {
        let mut menu = Self { page, back, scroll: 0.0 };
        if let Some(i) = page.rows.iter().position(|&it| lit(it, state)) {
            menu.center_on(i);
        }
        menu
    }

    pub fn page(&self) -> &'static Page {
        self.page
    }

    /// The list's top limit.
    fn top(&self) -> f32 {
        if self.back { CHILD_VIEW_TOP } else { VIEW_TOP }
    }

    /// The rows between the limits. Nothing of the list is drawn outside them.
    fn view_rect(&self) -> Rect {
        Rect::new(0, libm::roundf(self.top()) as i32, crate::WIDTH as i32, libm::roundf(VIEW_BOTTOM) as i32)
    }

    /// Every pixel the BACK header draws on; nothing on a first page.
    fn header_rect(&self) -> Rect {
        if self.back { Header::new().rect() } else { Rect::EMPTY }
    }

    /// Scrolls option `i` as near the middle as the limits allow.
    fn center_on(&mut self, i: usize) {
        self.scroll_to((i as f32 + 0.5) * PITCH - (VIEW_BOTTOM - self.top()) / 2.0);
    }

    fn max_scroll(&self) -> f32 {
        (self.page.rows.len() as f32 * PITCH - (VIEW_BOTTOM - self.top())).max(0.0)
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
        self.top() + (i as f32 + 0.5) * PITCH - self.scroll
    }

    /// Indices of the options at least partly between the limits.
    fn in_view(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.page.rows.len()).filter(|&i| {
            let y = self.row_y(i);
            y + PILL_HALF_H > self.top() && y - PILL_HALF_H < VIEW_BOTTOM
        })
    }

    fn pill(&self, i: usize) -> Pill {
        Pill::new(self.row_y(i), label(self.page.rows[i]))
    }

    /// How opaque the list is at height `y`, from 0 to 1.
    fn opacity(&self, y: f32) -> f32 {
        let below = self.max_scroll() - self.scroll;
        edge_opacity(self.scroll, y - self.top()) * edge_opacity(below, VIEW_BOTTOM - y)
    }

    /// The pixel at the center of `item`'s pill (or of the BACK header), or
    /// `None` if that is not on screen.
    pub fn button_center(&self, item: MenuItem) -> Option<(i32, i32)> {
        if item == MenuItem::Back {
            return self.back.then_some((CX as i32, HEADER_Y as i32));
        }
        let i = self.page.rows.iter().position(|&it| it == item)?;
        let (x, y) = self.pill(i).center();
        (self.top()..VIEW_BOTTOM).contains(&y).then_some((x as i32, y as i32))
    }

    /// The option tapped at `(x, y)`, if any, on the menu as drawn in
    /// `state`: the one whose row (its full height, between the limits)
    /// holds `y`, if `x` is left of the right end of its pill or the row
    /// shows a value (then the whole row's width is its). On a page with the
    /// BACK header, everything above the list is BACK.
    pub fn hit_test(&self, x: i32, y: i32, state: &State) -> Option<MenuItem> {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        if self.back && y < self.top() {
            return Some(MenuItem::Back);
        }
        if !(self.top()..VIEW_BOTTOM).contains(&y) {
            return None;
        }
        let i = libm::floorf((y - self.top() + self.scroll) / PITCH) as usize;
        let rows = self.page.rows;
        (i < rows.len() && (x <= self.pill(i).x1 || value(rows[i], state).is_some())).then(|| rows[i])
    }

    /// Whether option `i` is lit in `state`, and the color it lights in.
    fn style(&self, i: usize, state: &State) -> (bool, Color) {
        let item = self.page.rows[i];
        let accent = match item {
            MenuItem::Gauge(_) | MenuItem::HotSwap(_) => SELECTED,
            MenuItem::Demo | MenuItem::Open(_) | MenuItem::Back => color::WHITE,
        };
        (lit(item, state), accent)
    }

    /// Every pixel option `i` draws on, but for its value: its pill when lit,
    /// else its label.
    fn ink_bounds(&self, i: usize, state: &State) -> Rect {
        let p = self.pill(i);
        let r = match self.style(i, state) {
            (true, _) => p.bounds(),
            (false, _) => font::MENU.ink_rect(label(self.page.rows[i]), p.text_x, p.baseline, Align::Left),
        };
        r.intersect(&self.view_rect())
    }

    /// Option `i`'s value as placed, and its text and color, if its row shows
    /// one in `state`.
    fn placed_value(&self, i: usize, state: &State) -> Option<(Value, &'static str, Color)> {
        let (text, color) = value(self.page.rows[i], state)?;
        Some((Value::new(self.row_y(i), text), text, color))
    }

    /// Every pixel option `i`'s value draws on in `state`; nothing if its row
    /// shows none.
    fn value_bounds(&self, i: usize, state: &State) -> Rect {
        self.placed_value(i, state).map_or(Rect::EMPTY, |(v, ..)| v.rect.intersect(&self.view_rect()))
    }

    /// What to redraw to turn `old`, on screen as drawn in `old_state`, into
    /// this menu in `state`: where each option and value was and where it now
    /// is. Everywhere else shows the dimmed gauge either way. The BACK header
    /// is the same on every page that has it, so it counts only when it comes
    /// or goes.
    pub fn changes(&self, old: &Menu, old_state: &State, state: &State) -> Rects {
        let mut rects = Rects::EMPTY;
        if old.back != self.back {
            rects.add(old.header_rect());
            rects.add(self.header_rect());
        }
        for (m, state) in [(old, old_state), (self, state)] {
            for i in m.in_view() {
                rects.add(m.ink_bounds(i, state));
                rects.add(m.value_bounds(i, state));
            }
        }
        rects
    }

    /// Draws the options over what is on screen (the dimmed gauge), clipped
    /// to `clips`, as `state` lights them and with the values it gives.
    /// `labels` keeps their text from one frame to the next.
    pub fn draw(&self, cv: &mut Canvas, labels: &mut Labels, state: &State, clips: &[Rect]) {
        if self.back {
            let header = Header::new();
            let bounds = header.rect();
            if clips.iter().any(|c| c.intersects(&bounds)) {
                let text = Placed { mask: labels.get(label(MenuItem::Back)), x: header.text_x, y: header.baseline };
                for clip in clips {
                    Self::draw_header(cv, &header, &text, clip.intersect(&bounds));
                }
            }
        }
        for i in self.in_view() {
            let bounds = self.ink_bounds(i, state);
            if clips.iter().any(|c| c.intersects(&bounds)) {
                let (lit, accent) = self.style(i, state);
                let p = self.pill(i);
                let text = Placed { mask: labels.get(label(self.page.rows[i])), x: p.text_x, y: p.baseline };
                for clip in clips {
                    let clip = clip.intersect(&bounds);
                    if lit {
                        self.draw_pill(cv, &p, &text, accent, clip);
                    } else {
                        self.draw_label(cv, &text, clip);
                    }
                }
            }
            let bounds = self.value_bounds(i, state);
            if let Some((v, text, color)) = self.placed_value(i, state)
                && clips.iter().any(|c| c.intersects(&bounds))
            {
                let text = Placed { mask: labels.get(text), x: v.text_x, y: v.baseline };
                for clip in clips {
                    self.draw_value(cv, &v, &text, color, clip.intersect(&bounds));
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

    /// The BACK header: white, unfaded.
    fn draw_header(cv: &mut Canvas, header: &Header, text: &Placed, clip: Rect) {
        cv.shade(header.chevron_rect(), clip, |x, y| {
            let a = coverage(header.chevron_sdf(x, y));
            (a != 0).then_some((color::WHITE, a))
        });
        cv.shade(text.rect(), clip, |x, y| {
            let a = text.at(x, y);
            (a != 0).then_some((color::WHITE, a))
        });
    }

    /// An unlit option: white text.
    fn draw_label(&self, cv: &mut Canvas, text: &Placed, clip: Rect) {
        let mut fade = self.row_fade();
        cv.shade(text.rect(), clip, |x, y| {
            let a = text.at(x, y) as u32;
            (a != 0).then(|| (color::WHITE, ((a * fade(y)) >> 8) as u8))
        });
    }

    /// A row's value, in `color`, faded towards the list's limits like the
    /// labels and towards the right limit when it overflows.
    fn draw_value(&self, cv: &mut Canvas, v: &Value, text: &Placed, color: Color, clip: Rect) {
        let mut fade = self.row_fade();
        cv.shade(text.rect(), clip, |x, y| {
            let a = text.at(x, y) as u32;
            (a != 0).then(|| {
                let a = (a * fade(y)) >> 8;
                (color, ((a * (v.opacity(x) * 256.0 + 0.5) as u32) >> 8) as u8)
            })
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

    /// No more options than fit.
    static SHORT: Page = Page {
        label: "SHORT",
        rows: &[MenuItem::Gauge(GaugeKind::Boost), MenuItem::Gauge(GaugeKind::OilTemp), MenuItem::Gauge(GaugeKind::Tach), MenuItem::Demo],
    };

    fn st(active: GaugeKind) -> State {
        State { active, hot_swap: None, demo: false }
    }

    fn long() -> Menu {
        Menu::root(&LONG, &st(GaugeKind::Boost))
    }

    /// The main page, scrolled to bring option `i` to the middle.
    fn showing(i: usize) -> Menu {
        let mut m = Menu::root(&MAIN, &st(GaugeKind::Boost));
        m.center_on(i);
        m
    }

    #[test]
    fn hit_testing() {
        for demo in [false, true] {
            let s = State { demo, ..st(GaugeKind::Boost) };
            for (i, &item) in MAIN.rows.iter().enumerate() {
                let m = showing(i);
                let (x, y) = m.button_center(item).expect("in view");
                assert_eq!(m.hit_test(x, y, &s), Some(item));
                // The tap area runs from the screen's left edge to the pill's
                // right end: just inside that hits, just outside misses.
                let p = m.pill(i);
                let (y, x1) = (p.cy as i32, p.x1 as i32);
                assert_eq!(m.hit_test(0, y, &s), Some(item), "{item:?} at the left edge");
                assert_eq!(m.hit_test(x1 - 2, y, &s), Some(item), "{item:?} right end");
                assert_eq!(m.hit_test(x1 + 2, y, &s), None, "{item:?} past right end");
                // It fills the row's height: either side of the boundary with
                // the next option is this one, then the next.
                let edge = p.cy + PITCH / 2.0;
                assert_eq!(m.hit_test(x, (edge - 1.0) as i32, &s), Some(item), "{item:?} bottom");
                assert_eq!(m.hit_test(x, (edge + 0.5) as i32, &s), MAIN.rows.get(i + 1).copied(), "{item:?} below");
            }
        }
        // Above the main page's options, and to their right.
        let m = showing(0);
        assert_eq!(m.hit_test(CX as i32, crate::px_i(30.0), &st(GaugeKind::Boost)), None);
        assert_eq!(m.hit_test(crate::px_i(460.0), CY as i32, &st(GaugeKind::Boost)), None);
    }

    #[test]
    fn a_menu_that_fits_does_not_scroll() {
        let mut m = Menu::root(&SHORT, &st(GaugeKind::Tach));
        assert_eq!(m.max_scroll(), 0.0);
        m.drag(-200);
        assert_eq!(m.scroll, 0.0);
        // No fades: fully opaque right up to both limits.
        assert_eq!(m.opacity(VIEW_TOP + 0.5), 1.0);
        assert_eq!(m.opacity(VIEW_BOTTOM - 0.5), 1.0);
        for i in 0..SHORT.rows.len() {
            let p = m.pill(i);
            assert!(p.cy - PILL_HALF_H >= VIEW_TOP && p.cy + PILL_HALF_H <= VIEW_BOTTOM, "option {i}");
        }
    }

    #[test]
    fn standard_menu_fits_without_scrolling() {
        for kind in GaugeKind::ALL {
            let m = Menu::root(&MAIN, &st(kind));
            assert_eq!(m.max_scroll(), 0.0, "{kind:?}");
            for &item in MAIN.rows {
                let (_, y) = m.button_center(item).expect("every option in view");
                assert_eq!(m.opacity(y as f32), 1.0, "{kind:?} {item:?}");
            }
        }
    }

    #[test]
    fn tap_areas_meet_with_no_gap() {
        for kind in GaugeKind::ALL {
            let m = Menu::root(&MAIN, &st(kind));
            // Down a column inside every row, each pixel between the limits hits a
            // row, and the rows come in list order with no gap.
            let x = crate::px_i(120.0);
            let hits: Vec<MenuItem> = (libm::ceilf(VIEW_TOP) as i32..VIEW_BOTTOM as i32)
                .map(|y| m.hit_test(x, y, &st(kind)).unwrap_or_else(|| panic!("{kind:?}: no row at y = {y}")))
                .collect();
            let mut order = hits.clone();
            order.dedup();
            assert_eq!(order, MAIN.rows, "{kind:?}");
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
        let last = m.row_y(LONG.rows.len() - 1);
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
        let p = m.pill(0);
        assert!(p.cy < VIEW_TOP && p.cy + PILL_HALF_H > VIEW_TOP);
        let x = ((p.x0 + p.x1) / 2.0) as i32;
        let s = st(GaugeKind::Boost);
        assert_eq!(m.hit_test(x, VIEW_TOP as i32 + 3, &s), Some(LONG.rows[0]));
        assert_eq!(m.hit_test(x, VIEW_TOP as i32 - 3, &s), None);
        // And it isn't drawn above the limit either.
        assert!(m.changes(&m, &s, &s).bounds().y0 >= VIEW_TOP as i32);
    }

    #[test]
    fn opens_with_the_active_gauge_in_view() {
        // The gauges are far down this list.
        static DEEP: Page = Page {
            label: "DEEP",
            rows: &[
                MenuItem::Demo,
                MenuItem::Demo,
                MenuItem::Demo,
                MenuItem::Demo,
                MenuItem::Gauge(GaugeKind::Boost),
                MenuItem::Gauge(GaugeKind::OilTemp),
                MenuItem::Gauge(GaugeKind::Tach),
            ],
        };
        for (i, &item) in DEEP.rows.iter().enumerate().skip(4) {
            let MenuItem::Gauge(kind) = item else { unreachable!() };
            let m = Menu::root(&DEEP, &st(kind));
            let y = m.row_y(i);
            assert!(y - PILL_HALF_H >= VIEW_TOP && y + PILL_HALF_H <= VIEW_BOTTOM, "{kind:?} at {y}");
            assert_eq!(m.opacity(y), 1.0, "{kind:?}");
        }
        // Boost can be scrolled to the middle.
        assert_eq!(Menu::root(&DEEP, &st(GaugeKind::Boost)).row_y(4), CY);
    }

    #[test]
    fn pills_fit_on_the_round_panel() {
        // Every pixel of every pill drawn between the limits, at every scroll
        // position, stays well inside the panel.
        let r = crate::WIDTH.min(crate::HEIGHT) as f32 / 2.0;
        let steps = 24;
        for mut m in [long(), Menu::child(&LONG, &st(GaugeKind::Boost)), Menu::child(&HOT_SWAP, &st(GaugeKind::Boost))] {
            for step in 0..=steps {
                m.scroll = m.max_scroll() * step as f32 / steps as f32;
                for i in m.in_view() {
                    let p = m.pill(i);
                    let b = p.bounds().intersect(&m.view_rect());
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
        let settings = Menu::child(&SETTINGS, &st(GaugeKind::Boost));
        let pills = MAIN.rows.iter().enumerate().map(|(i, &item)| (item, showing(i), i)).chain(SETTINGS.rows.iter().enumerate().map(|(i, &item)| (item, settings, i)));
        for (item, m, i) in pills {
            let p = m.pill(i);
            let ink = font::MENU.ink_rect(label(item), p.text_x, p.baseline, Align::Left);
            // Same gap either side of the text.
            let (before, after) = (ink.x0 as f32 - p.x0, p.x1 - ink.x1 as f32);
            assert!((before - after).abs() < 0.01, "{item:?}: {before} before, {after} after");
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
        m.draw(&mut cv, &mut Labels::new(), &st(GaugeKind::OilTemp), &[SCREEN]);
        let dimmed = color::darken(color::WHITE, BACKDROP_KEEP);
        let view = m.view_rect();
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
        let mut checked = Vec::new();
        // The main page and Settings as they open on each gauge, and the hot
        // swap page as it opens on each choice. Between them, these show
        // every option's label unlit and clear of the fades.
        let mut cases = Vec::new();
        for active in GaugeKind::ALL {
            let s = st(active);
            cases.extend([(Menu::root(&MAIN, &s), s), (Menu::child(&SETTINGS, &s), s)]);
        }
        for hot_swap in core::iter::once(None).chain(GaugeKind::ALL.map(Some)) {
            let s = State { hot_swap, ..st(GaugeKind::Boost) };
            cases.push((Menu::child(&HOT_SWAP, &s), s));
        }
        for (m, s) in cases {
            {
                let view = m.view_rect();
                let draw = |labels: &mut Labels| {
                    let mut fb = alloc::vec![color::BLACK; w * h];
                    m.draw(&mut Canvas::new(&mut fb, w, h), labels, &s, &[SCREEN]);
                    fb
                };
                // Drawing from a warm cache gives the same as from a cold one.
                let mut labels = Labels::new();
                let cold = draw(&mut labels);
                let warm = draw(&mut labels);
                assert!(cold == warm, "{s:?}");
                // And each unlit label clear of the fades is exactly what the
                // font draws at that spot.
                for i in m.in_view() {
                    let (item, p) = (m.page.rows[i], m.pill(i));
                    let text = label(item);
                    let ink = font::MENU.ink_rect(text, p.text_x, p.baseline, Align::Left);
                    let opaque = (ink.y0..ink.y1).all(|y| m.opacity(y as f32 + 0.5) == 1.0);
                    if m.style(i, &s).0 || ink.y0 < view.y0 || ink.y1 > view.y1 || !opaque {
                        continue;
                    }
                    let mut fb = alloc::vec![color::BLACK; w * h];
                    let mut cv = Canvas::new(&mut fb, w, h);
                    let ink = font::MENU.draw(&mut cv, text, p.text_x, p.baseline, Align::Left, color::WHITE, SCREEN);
                    for y in ink.y0..ink.y1 {
                        for x in ink.x0..ink.x1 {
                            let got = warm[y as usize * w + x as usize];
                            assert_eq!(got, cv.get(x, y), "{item:?} at ({x}, {y}), opened in {s:?}");
                        }
                    }
                    checked.push(item);
                }
            }
        }
        for &item in MAIN.rows.iter().chain(SETTINGS.rows).chain(HOT_SWAP.rows) {
            assert!(checked.contains(&item), "{item:?}'s label was never checked");
        }
    }

    #[test]
    fn the_pages() {
        use GaugeKind::*;
        assert_eq!(MAIN.rows, [MenuItem::Gauge(Boost), MenuItem::Gauge(OilTemp), MenuItem::Gauge(Coolant), MenuItem::Gauge(Tach), MenuItem::Open(&SETTINGS)]);
        assert_eq!(SETTINGS.rows, [MenuItem::Demo, MenuItem::Open(&HOT_SWAP)]);
        assert_eq!(HOT_SWAP.rows, [MenuItem::HotSwap(None), MenuItem::HotSwap(Some(Boost)), MenuItem::HotSwap(Some(OilTemp)), MenuItem::HotSwap(Some(Coolant)), MenuItem::HotSwap(Some(Tach))]);
        assert_eq!(label(MenuItem::Open(&SETTINGS)), "SETTINGS");
        assert_eq!(label(MenuItem::Open(&HOT_SWAP)), "HOT SWAP");
        assert_eq!(label(MenuItem::HotSwap(None)), "NONE");
        assert_eq!(label(MenuItem::HotSwap(Some(Coolant))), "COOLANT");
        assert_eq!(label(MenuItem::Back), "BACK");
    }

    #[test]
    fn child_pages_leave_the_top_row_to_back() {
        let s = st(GaugeKind::Boost);
        let (root, child) = (Menu::root(&MAIN, &s), Menu::child(&SETTINGS, &s));
        // DEMO sits directly under the header.
        let (_, y) = child.button_center(MenuItem::Demo).unwrap();
        assert!((y as f32 - (CHILD_VIEW_TOP + PITCH / 2.0)).abs() <= 1.0);
        // Everything above the list is BACK, all the way across.
        for x in [2, CX as i32, crate::WIDTH as i32 - 3] {
            for y in [2, HEADER_Y as i32, CHILD_VIEW_TOP as i32 - 1] {
                assert_eq!(child.hit_test(x, y, &s), Some(MenuItem::Back), "({x}, {y})");
            }
        }
        assert_eq!(child.button_center(MenuItem::Back), Some((CX as i32, HEADER_Y as i32)));
        // The root has no BACK.
        assert_eq!(root.hit_test(CX as i32, 2, &s), None);
        assert_eq!(root.button_center(MenuItem::Back), None);
        // A short child list doesn't scroll, and below its last row is empty.
        assert_eq!(child.max_scroll(), 0.0);
        let (_, last) = child.button_center(*SETTINGS.rows.last().unwrap()).unwrap();
        assert_eq!(child.hit_test(crate::px_i(120.0), (last as f32 + PITCH) as i32, &s), None);
    }

    #[test]
    fn back_header_sits_centered_above_the_list() {
        let (w, h) = (crate::WIDTH, crate::HEIGHT);
        let child = Menu::child(&SETTINGS, &st(GaugeKind::Boost));
        let mut fb = alloc::vec![color::BLACK; w * h];
        child.draw(&mut Canvas::new(&mut fb, w, h), &mut Labels::new(), &st(GaugeKind::Boost), &[SCREEN]);
        // Everything drawn above the list is the header, inside its rect.
        let head = child.header_rect();
        let mut ink = Rect::EMPTY;
        for y in 0..CHILD_VIEW_TOP as i32 {
            for x in 0..w as i32 {
                if fb[y as usize * w + x as usize] != color::BLACK {
                    assert!(head.contains(x, y), "({x}, {y}) outside the header");
                    ink = ink.union(&Rect::new(x, y, x + 1, y + 1));
                }
            }
        }
        // Centered, about a capital tall, clear of the list and inside the panel.
        assert!(((ink.x0 + ink.x1) / 2 - CX as i32).abs() <= 1, "{ink:?}");
        assert!((ink.height() - font::MENU.cap_height).abs() <= 2, "{ink:?}");
        assert!(head.y1 <= CHILD_VIEW_TOP as i32);
        let r = crate::WIDTH.min(crate::HEIGHT) as f32 / 2.0 - px(4.0);
        for (x, y) in [(head.x0, head.y0), (head.x1, head.y0), (head.x0, head.y1), (head.x1, head.y1)] {
            assert!(libm::hypotf(x as f32 - CX, y as f32 - CY) < r, "({x}, {y})");
        }
        // A root draws no header.
        assert_eq!(Menu::root(&MAIN, &st(GaugeKind::Boost)).header_rect(), Rect::EMPTY);
    }

    #[test]
    fn demo_shows_on_or_off_at_the_right() {
        let off = st(GaugeKind::Boost);
        let on = State { demo: true, ..off };
        assert_eq!(label(MenuItem::Demo), "DEMO");
        assert_eq!(value(MenuItem::Demo, &off), Some(("OFF", color::WHITE)));
        assert_eq!(value(MenuItem::Demo, &on), Some(("ON", color::GOLD)));
        let i = SETTINGS.rows.iter().position(|&it| it == MenuItem::Demo).unwrap();
        for s in [off, on] {
            let m = Menu::child(&SETTINGS, &s);
            assert!(!m.style(i, &s).0, "DEMO is never a lit pill");
            let p = m.pill(i);
            let label_ink = font::MENU.ink_rect("DEMO", p.text_x, p.baseline, Align::Left);
            let v = m.value_bounds(i, &s);
            assert!(label_ink.x1 < CX as i32 && v.x0 >= CX as i32, "{label_ink:?} {v:?}");
        }
    }

    #[test]
    fn values_line_up_with_the_labels_mirrored() {
        for cy in [CY - PITCH, CY, CY + PITCH] {
            let mirrored = 2.0 * CX - Pill::new(cy, "DEMO").text_x as f32;
            let v = Value::new(cy, "OFF");
            assert!((v.rect.x1 as f32 - mirrored).abs() <= 1.0, "at {cy}: {:?} vs {mirrored}", v.rect);
            assert_eq!(v.overflow, 0.0);
        }
    }

    #[test]
    fn long_values_start_at_the_centerline_and_fade_off_the_right() {
        let v = Value::new(CY, "TIRE PRESSURES");
        assert!(v.overflow > FADE_LEN, "{}", v.overflow);
        assert!((v.rect.x0 - CX as i32).abs() <= 1, "{:?}", v.rect);
        assert!(v.rect.x1 as f32 <= v.right + 0.5);
        assert_eq!(v.opacity(CX + 0.5), 1.0);
        assert!(v.opacity(v.right - 0.5) < 0.05);
        // A value that fits doesn't fade.
        let short = Value::new(CY, "ON");
        assert_eq!(short.opacity(short.right - 0.5), 1.0);
    }

    #[test]
    fn rows_with_values_tap_across_the_whole_width() {
        let s = st(GaugeKind::Boost);
        let m = Menu::child(&SETTINGS, &s);
        let (_, y) = m.button_center(MenuItem::Demo).unwrap();
        for x in [2, CX as i32, crate::px_i(440.0)] {
            assert_eq!(m.hit_test(x, y, &s), Some(MenuItem::Demo), "x = {x}");
        }
    }

    #[test]
    fn the_selected_gauge_lights_red() {
        let s = st(GaugeKind::Tach);
        let i = MAIN.rows.iter().position(|&it| it == MenuItem::Gauge(GaugeKind::Tach)).unwrap();
        assert_eq!(Menu::root(&MAIN, &s).style(i, &s), (true, SELECTED));
    }

    #[test]
    fn values_stay_inside_the_panel() {
        let r = crate::WIDTH.min(crate::HEIGHT) as f32 / 2.0 - px(4.0);
        for hot_swap in core::iter::once(None).chain(GaugeKind::ALL.map(Some)) {
            for demo in [false, true] {
                let s = State { active: GaugeKind::Boost, hot_swap, demo };
                let m = Menu::child(&SETTINGS, &s);
                for i in m.in_view() {
                    let b = m.value_bounds(i, &s);
                    if b.is_empty() {
                        continue;
                    }
                    for (x, y) in [(b.x0, b.y0), (b.x1, b.y0), (b.x0, b.y1), (b.x1, b.y1)] {
                        assert!(libm::hypotf(x as f32 - CX, y as f32 - CY) < r, "{s:?} row {i}: ({x}, {y})");
                    }
                }
            }
        }
    }

    #[test]
    fn hot_swap_row_shows_the_choice_on_the_middle_line() {
        use GaugeKind::*;
        let row = MenuItem::Open(&HOT_SWAP);
        assert_eq!(value(row, &st(Boost)), Some(("NONE", color::WHITE)));
        assert_eq!(value(row, &State { hot_swap: Some(Coolant), ..st(Boost) }), Some(("COOLANT", SELECTED)));
        let (_, y) = Menu::child(&SETTINGS, &st(Boost)).button_center(row).unwrap();
        assert!((y as f32 - CY).abs() <= 1.0, "{y}");
    }

    #[test]
    fn every_gauge_name_fits_right_of_center_on_the_hot_swap_row() {
        let s = st(GaugeKind::Boost);
        let m = Menu::child(&SETTINGS, &s);
        let i = SETTINGS.rows.iter().position(|&it| it == MenuItem::Open(&HOT_SWAP)).unwrap();
        let p = m.pill(i);
        let label_ink = font::MENU.ink_rect("HOT SWAP", p.text_x, p.baseline, Align::Left);
        for kind in GaugeKind::ALL {
            let v = Value::new(p.cy, gauge_name(kind));
            assert_eq!(v.overflow, 0.0, "{kind:?}");
            assert!(v.rect.x0 > label_ink.x1 && v.rect.x0 >= CX as i32, "{kind:?}: {:?}", v.rect);
        }
    }

    #[test]
    fn the_hot_swap_page_lights_the_choice_and_opens_on_it() {
        for hot_swap in core::iter::once(None).chain(GaugeKind::ALL.map(Some)) {
            let s = State { hot_swap, ..st(GaugeKind::Boost) };
            let m = Menu::child(&HOT_SWAP, &s);
            let i = HOT_SWAP.rows.iter().position(|&it| it == MenuItem::HotSwap(hot_swap)).unwrap();
            assert_eq!(m.style(i, &s), (true, SELECTED), "{hot_swap:?}");
            // Only the choice is lit, not the active gauge.
            assert_eq!((0..HOT_SWAP.rows.len()).filter(|&j| m.style(j, &s).0).count(), 1, "{hot_swap:?}");
            let y = m.row_y(i);
            assert!(y - PILL_HALF_H >= m.top() && y + PILL_HALF_H <= VIEW_BOTTOM, "{hot_swap:?} at {y}");
            assert_eq!(m.opacity(y), 1.0, "{hot_swap:?}");
        }
        // Five rows under the header: it scrolls.
        assert!(Menu::child(&HOT_SWAP, &st(GaugeKind::Boost)).max_scroll() > 0.0);
    }
}
