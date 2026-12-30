//! The touch menu: pages of options in a column hugging the left edge of the
//! round panel, over a dimmed gauge, with a fixed selector across the middle,
//! as long as the page's labels need.
//!
//! The options slide under the selector with a drag and, once the finger
//! lifts, snap into it; tapping an option's row slides it in. Once an option
//! has settled in the selector, its value shows to the right, and tapping the
//! value acts: on the main page it opens the gauge page for ACTIVE or HOT SWAP,
//! or the BRIGHTNESS or AUTO DIM page, steps SHIFT SHOW to its next choice, or
//! turns DEMO on or off; on a gauge page, SELECT makes the option in the
//! selector that gauge and goes back. The BRIGHTNESS and AUTO DIM pages aren't
//! lists: there the selector is a slider (see [`slider`]).
//!
//! Every page has a fixed header at the top: EXIT on the page the menu opens
//! on, which closes it, and BACK on a page opened from another, above a thin
//! line where the list begins. The options sit between that line and a bottom
//! limit mirroring it across the selector, and fade out the same way into
//! each, wherever the list has moved to.

pub mod slider;

use alloc::vec::Vec;

use crate::brightness::Brightness;
use crate::canvas::Canvas;
use crate::color::{self, Color};
use crate::dial::{self, CX, CY};
use crate::font::{self, Align};
use crate::gauges::GaugeKind;
use crate::geom::{Rect, Rects};
use crate::px;
use crate::raster::{Mask, coverage, sdf_segment};
use crate::shift::ShiftShow;

/// An option on a page, and what tapping its value does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    /// The active gauge. Its value opens [`ACTIVE_GAUGES`].
    Active,
    /// The hot swap gauge. Its value opens [`HOT_SWAP_GAUGES`].
    HotSwap,
    /// The display's brightness. Its value opens the BRIGHTNESS page.
    Brightness,
    /// Its brightness while the headlights are on. Its value opens the AUTO
    /// DIM page.
    AutoDim,
    /// Which gauges show the shift light. Its value steps to the next choice.
    ShiftShow,
    /// Demo mode. Its value turns it on or off.
    Demo,
    /// A choice of active gauge. Its value, SELECT, makes it the active gauge
    /// and goes back.
    PickActive(GaugeKind),
    /// A choice of hot swap gauge, or of none. Its value, SELECT, makes it the
    /// hot swap gauge and goes back.
    PickHotSwap(Option<GaugeKind>),
}

/// A page of the menu.
pub struct Page {
    pub rows: &'static [MenuItem],
}

impl Page {
    /// The row that holds `item`, if one does.
    pub fn row(&self, item: MenuItem) -> Option<usize> {
        self.rows.iter().position(|&it| it == item)
    }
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
        write!(f, "Page{:?}", self.rows)
    }
}

/// The page the menu opens on.
pub static MAIN: Page = Page { rows: &[MenuItem::Active, MenuItem::HotSwap, MenuItem::Brightness, MenuItem::AutoDim, MenuItem::ShiftShow, MenuItem::Demo] };

/// The choices for the active gauge.
pub static ACTIVE_GAUGES: Page = Page {
    rows: &[
        MenuItem::PickActive(GaugeKind::Boost),
        MenuItem::PickActive(GaugeKind::OilTemp),
        MenuItem::PickActive(GaugeKind::Coolant),
        MenuItem::PickActive(GaugeKind::IntakeTemp),
        MenuItem::PickActive(GaugeKind::Mixture),
        MenuItem::PickActive(GaugeKind::Tach),
    ],
};

/// The choices for the gauge a double tap swaps to.
pub static HOT_SWAP_GAUGES: Page = Page {
    rows: &[
        MenuItem::PickHotSwap(None),
        MenuItem::PickHotSwap(Some(GaugeKind::Boost)),
        MenuItem::PickHotSwap(Some(GaugeKind::OilTemp)),
        MenuItem::PickHotSwap(Some(GaugeKind::Coolant)),
        MenuItem::PickHotSwap(Some(GaugeKind::IntakeTemp)),
        MenuItem::PickHotSwap(Some(GaugeKind::Mixture)),
        MenuItem::PickHotSwap(Some(GaugeKind::Tach)),
    ],
};

/// The fixed header at the top of a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Header {
    /// On the page the menu opens on: closes the menu.
    Exit,
    /// On a page opened from another: back to that one.
    Back,
}

/// What a tap on the menu lands on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The header, which takes everything above the list.
    Header,
    /// The value beside the selector, there once an option has settled in it.
    Value,
    /// Option `i`'s row, its full height across the screen's full width,
    /// but never the selector's own row.
    Row(usize),
}

/// What the menu's values show, and which option each page opens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub active: GaugeKind,
    /// The gauge a double tap swaps to, if one is chosen.
    pub hot_swap: Option<GaugeKind>,
    pub demo: bool,
    /// Which gauges show the shift light.
    pub shift_show: ShiftShow,
    pub brightness: Brightness,
    /// The brightness while the headlights are on.
    pub dimmed: Brightness,
}

// Sizes at the 480 px design size, scaled to the panel.
/// Half the selector's height.
const SELECTOR_HALF_H: f32 = px(30.0);
/// Distance between the centers of neighboring options.
const PITCH: f32 = px(70.0);
/// The limits, past which nothing of the list is drawn or tapped, and into
/// which options fade. The top one is where the header's tap area ends and
/// the list's begins, marked by a thin line just above it. The bottom one
/// mirrors it across the selector, so the options at rest nearest each limit
/// fade alike.
const VIEW_TOP: f32 = CY - 2.5 * PITCH + px(28.0);
const VIEW_BOTTOM: f32 = 2.0 * CY - VIEW_TOP;
/// The thickness of the line above VIEW_TOP.
const RULE_W: f32 = px(2.0);
/// The middle of the header: a little below halfway between the top of the
/// screen and the line.
const HEADER_Y: f32 = (VIEW_TOP - RULE_W) / 2.0 + px(8.0);
/// Options fade out over this distance into each limit, the same at the top
/// and bottom and for every option, wherever the list is.
const FADE_LEN: f32 = PITCH / 2.0;
/// The column of labels follows the panel's curved left edge, kept inside
/// this radius, lined up with the dial's outer edge.
const LEFT_EDGE_R: f32 = dial::BLOCK_R_OUT;
/// Space between the column's left edge and the start of each label. On the
/// selector's row that puts the text 20 px from the panel's edge.
const LABEL_INSET: f32 = px(9.0);
/// The least space between a value and the selector's end, and between a
/// value that fits and the panel's edge. A value too long for its space
/// fades out over this distance at each end, however far it overflows.
const VALUE_MARGIN: f32 = px(12.0);
/// How far in from the panel's edge a value too long for its space has
/// faded out completely, and is cut off.
const VALUE_GONE_INSET: f32 = px(10.0);
/// A value too long for its space scrolls back and forth this fast, in
/// pixels per second, to show its end,
const VALUE_SCROLL_PX_PER_S: f32 = px(30.0);
/// holding this long at each end.
pub const VALUE_HOLD_MS: u64 = 1_500;
/// Space between the end of a page's longest label and the selector's
/// slanted edge across its middle.
const SELECTOR_GAP: f32 = px(18.0);
/// How far the selector's right edge leans: pixels across per pixel down,
/// its top running further right than its bottom (about 27° from upright).
const SLANT: f32 = 0.5;
/// The radius of the selector's bottom right corner. The top right corner
/// is sharper and gets a smaller radius, so the two read the same (see
/// [`Selector::new`]).
const CORNER_R: f32 = px(10.0);
/// How much of the gauge shows through behind the menu (0–255).
const BACKDROP_KEEP: u8 = 56;
/// The selector: darker than the dial's warning red, which stays the
/// brightest red on screen.
const SELECTOR: Color = color::rgb(0xC7, 0x17, 0x17);
/// Half the stroke of a header's mark, to match the menu's letters.
const MARK_HALF_W: f32 = px(2.5);
/// Space between a header's mark and its word.
const MARK_GAP: f32 = px(14.0);
/// How long the list takes to slide an option into the selector, in ms.
pub const SLIDE_MS: u64 = 200;

/// Dims the whole screen and draws the header's line over it: the part of
/// the menu that never changes while it is open, ready for the rest to go
/// over it. The selector, sized to each page's labels, goes with the rest.
pub fn draw_backdrop(cv: &mut Canvas) {
    let all = cv.bounds();
    cv.dim(all, BACKDROP_KEEP);
    cv.fill_rect(rule_rect(), SELECTOR);
}

/// The line between the header and the list: whole rows, right across the
/// panel, ending where the list's rows begin.
fn rule_rect() -> Rect {
    let bottom = libm::roundf(VIEW_TOP) as i32;
    Rect::new(0, bottom - (libm::roundf(RULE_W) as i32).max(1), crate::WIDTH as i32, bottom)
}

/// The left edge of the column of labels at height `cy`: as far left as a
/// circle of radius SELECTOR_HALF_H centered on the row goes while staying inside
/// LEFT_EDGE_R. Past the curve's reach, which only options scrolled mostly out
/// of view get to, it keeps to its end.
fn column_left(cy: f32) -> f32 {
    let (r, dy) = (LEFT_EDGE_R - SELECTOR_HALF_H, cy - CY);
    CX - libm::sqrtf((r * r - dy * dy).max(0.0)) - SELECTOR_HALF_H
}

/// Where the label of the row centered at height `cy` is drawn from: its pen
/// position and baseline.
fn place(cy: f32) -> (i32, i32) {
    (libm::roundf(column_left(cy) + LABEL_INSET) as i32, baseline(cy))
}

/// The baseline of a word whose capitals are centered at height `y`.
fn baseline(y: f32) -> i32 {
    y as i32 + font::MENU.cap_height / 2
}

/// The selector: a band across the middle of the panel that comes in square
/// from off the screen's left edge and ends in a straight edge leaning right,
/// its top longer than its bottom, with slightly rounded corners. The edge
/// crosses the band's middle SELECTOR_GAP past the longest label on its page,
/// so the shorter a page's labels, the more room it leaves for values.
struct Selector {
    /// Where the slanted edge would meet the top edge, were that corner sharp.
    top_x: f32,
    /// The slanted edge's outward normal.
    normal: (f32, f32),
    /// The center and radius of each rounded right corner.
    top: (f32, f32, f32),
    bottom: (f32, f32, f32),
    /// Its rightmost point, on the top corner.
    x1: f32,
}

impl Selector {
    /// The selector on `page`.
    fn new(page: &Page) -> Self {
        let (text_x, baseline) = place(CY);
        let ink_end = page.rows.iter().map(|&it| font::MENU.ink_rect(label(it), text_x, baseline, Align::Left).x1).fold(text_x, i32::max);
        Self::ending(ink_end as f32 + SELECTOR_GAP)
    }

    /// The selector whose slanted edge crosses the band's middle at `x`.
    fn ending(x: f32) -> Self {
        let (h, run) = (SELECTOR_HALF_H, 2.0 * SELECTOR_HALF_H * SLANT);
        let len = libm::hypotf(run, 2.0 * h);
        let top_x = x + SLANT * h;
        // The top corner's angle is under 90°, the bottom's over, so with one
        // radius the top would look the blunter. Instead both roundings start
        // the same distance from their corner along its edges: that distance
        // is r / tan(angle / 2), and the two angles add up to 180°.
        let half_tan = libm::tanf(libm::atanf(1.0 / SLANT) / 2.0);
        let (r_top, r_bottom) = (CORNER_R * half_tan * half_tan, CORNER_R);
        let top = (top_x - r_top * (len + run) / (2.0 * h), CY - h + r_top, r_top);
        let bottom = (top_x - run - r_bottom * (len - run) / (2.0 * h), CY + h - r_bottom, r_bottom);
        Selector { top_x, normal: (2.0 * h / len, run / len), top, bottom, x1: top.0 + r_top }
    }

    /// Left of this it is a plain band: its top and bottom edges are all of
    /// it there.
    fn straight_to(&self) -> f32 {
        self.bottom.0
    }

    /// Signed distance from `(x, y)` to its edge (negative inside), close
    /// enough to exact within a pixel of the edge for shading. Around each
    /// right corner, where the edge is that corner's arc, it's the distance to
    /// the arc; elsewhere, to the nearest of the three straight edges.
    fn sdf(&self, x: f32, y: f32) -> f32 {
        let (h2, run) = (2.0 * SELECTOR_HALF_H, 2.0 * SELECTOR_HALF_H * SLANT);
        let (cx, cy, r) = self.top;
        let (qx, qy) = (x - cx, y - cy);
        if qx >= 0.0 && qx * run - qy * h2 >= 0.0 {
            return libm::hypotf(qx, qy) - r;
        }
        let (cx, cy, r) = self.bottom;
        let (qx, qy) = (x - cx, y - cy);
        if qx >= 0.0 && qy * h2 - qx * run >= 0.0 {
            return libm::hypotf(qx, qy) - r;
        }
        let slanted = self.normal.0 * (x - self.top_x) + self.normal.1 * (y - (CY - SELECTOR_HALF_H));
        ((y - CY).abs() - SELECTOR_HALF_H).max(slanted)
    }

    /// How much of the pixel centered at `(x, y)` it covers, 0–255.
    fn covers(&self, x: f32, y: f32) -> u8 {
        let dy = (y - CY).abs() - SELECTOR_HALF_H;
        if dy >= 0.5 || x >= self.x1 + 0.5 {
            0
        } else if x <= self.straight_to() {
            coverage(dy)
        } else {
            coverage(self.sdf(x, y))
        }
    }

    /// Every pixel it touches.
    fn bounds(&self) -> Rect {
        Rect::bounding(0.0, CY - SELECTOR_HALF_H, self.x1, CY + SELECTOR_HALF_H).expand(1)
    }

    /// Draws it, clipped to `clip`.
    fn draw(&self, cv: &mut Canvas, clip: Rect) {
        cv.shade(self.bounds(), clip, |x, y| {
            let a = self.covers(x, y);
            (a != 0).then_some((SELECTOR, a))
        });
    }
}

/// Where the value beside the selector shows `text`: centered between the
/// selector's end and the panel's edge, at least VALUE_MARGIN from each. A
/// value too long for that starts VALUE_MARGIN past the selector's end and
/// scrolls between there and where its end shows in full. It fades out over
/// VALUE_MARGIN at each end of its space, gone at the selector's end and
/// VALUE_GONE_INSET in from the panel's edge, where it is cut off.
struct Value {
    /// Where the text is drawn from.
    text_x: i32,
    baseline: i32,
    /// Where a value too long for its space has faded out on its left and
    /// right; None when it fits.
    gone: Option<(f32, f32)>,
    /// Every pixel the value draws on: its ink, cut off where it is gone.
    rect: Rect,
    /// How far it scrolls left to show its end; 0 when it fits.
    travel: i32,
}

impl Value {
    /// `text` beside `selector`, scrolled `scroll` pixels left, but no
    /// further than it travels.
    fn new(text: &str, selector: &Selector, scroll: i32) -> Self {
        // On the selector's row the round panel's edge is its right side.
        let edge = crate::WIDTH as f32;
        let (left, right) = (selector.x1 + VALUE_MARGIN, edge - VALUE_MARGIN);
        let baseline = baseline(CY);
        let ink = font::MENU.ink_rect(text, 0, baseline, Align::Left);
        let (start, end) = (libm::ceilf(left) as i32, libm::roundf(right) as i32);
        // The margins are equal, so the middle between them is the middle
        // between the selector's end and the edge.
        let centered = libm::roundf((left + right - (ink.x0 + ink.x1) as f32) / 2.0) as i32;
        if centered + ink.x0 >= start && centered + ink.x1 <= end {
            return Value { text_x: centered, baseline, gone: None, rect: ink.offset(centered, 0), travel: 0 };
        }
        let gone = (selector.x1, edge - VALUE_GONE_INSET);
        let home = start - ink.x0;
        // Far enough left that its end comes out of the right fade.
        let travel = (home + ink.x1 - libm::floorf(gone.1 - VALUE_MARGIN) as i32).max(0);
        let text_x = home - scroll.clamp(0, travel);
        let ink = ink.offset(text_x, 0);
        let (x0, x1) = (ink.x0.max(libm::ceilf(gone.0) as i32), ink.x1.min(libm::roundf(gone.1) as i32));
        Value { text_x, baseline, gone: Some(gone), rect: Rect::new(x0, ink.y0, x1, ink.y1), travel }
    }

    /// How opaque the value is at `x`, from 0 to 1: when it overflows, faded
    /// towards where it is gone at each end.
    fn opacity(&self, x: f32) -> f32 {
        self.gone.map_or(1.0, |(left, right)| fade(x - left, VALUE_MARGIN) * fade(right - x, VALUE_MARGIN))
    }
}

/// A page's header as laid out: its mark (BACK's left-pointing chevron, or
/// EXIT's cross), then its word, centered on the panel above the list. It
/// doesn't scroll or fade.
struct Heading {
    header: Header,
    /// The x of the mark's strokes' left and right ends.
    x0: f32,
    x1: f32,
    /// The mark's vertical middle, and how far its strokes reach above and
    /// below it.
    mid_y: f32,
    reach: f32,
    /// Where the word is drawn from.
    text_x: i32,
    baseline: i32,
}

impl Heading {
    fn new(header: Header) -> Self {
        let cap = font::MENU.cap_height;
        let baseline = baseline(HEADER_Y);
        // As tall as the capitals: a chevron with arms at 45°, or a square cross.
        let mid_y = baseline as f32 - cap as f32 / 2.0;
        let reach = cap as f32 / 2.0 - MARK_HALF_W;
        let span = match header {
            Header::Back => reach,
            Header::Exit => 2.0 * reach,
        };
        let mark_w = span + 2.0 * MARK_HALF_W;
        let text = font::MENU.ink_rect(word(header), 0, baseline, Align::Left);
        let left = CX - (mark_w + MARK_GAP + text.width() as f32) / 2.0;
        let x0 = left + MARK_HALF_W;
        let text_x = libm::roundf(left + mark_w + MARK_GAP) as i32 - text.x0;
        Heading { header, x0, x1: x0 + span, mid_y, reach, text_x, baseline }
    }

    /// Signed distance from `(x, y)` to the mark's edge (negative inside).
    fn mark_sdf(&self, x: f32, y: f32) -> f32 {
        let (top, bottom) = (self.mid_y - self.reach, self.mid_y + self.reach);
        let stroke = |ay, by| sdf_segment(x, y, self.x0, ay, self.x1, by, MARK_HALF_W);
        match self.header {
            Header::Back => stroke(self.mid_y, top).min(stroke(self.mid_y, bottom)),
            Header::Exit => stroke(top, bottom).min(stroke(bottom, top)),
        }
    }

    /// Every pixel the mark can touch.
    fn mark_rect(&self) -> Rect {
        let (r, h) = (self.reach + MARK_HALF_W, MARK_HALF_W);
        Rect::bounding(self.x0 - h, self.mid_y - r, self.x1 + h, self.mid_y + r).expand(1)
    }

    /// Every pixel the header draws on.
    fn rect(&self) -> Rect {
        let text = font::MENU.ink_rect(word(self.header), self.text_x, self.baseline, Align::Left);
        self.mark_rect().union(&text)
    }

    /// Draws it, clipped to `clips`: white, unfaded.
    fn draw(&self, cv: &mut Canvas, labels: &mut Labels, clips: &[Rect]) {
        let bounds = self.rect();
        if !clips.iter().any(|c| c.intersects(&bounds)) {
            return;
        }
        let text = Placed { mask: labels.get(word(self.header)), x: self.text_x, y: self.baseline };
        for clip in clips {
            cv.shade(self.mark_rect(), *clip, |x, y| {
                let a = coverage(self.mark_sdf(x, y));
                (a != 0).then_some((color::WHITE, a))
            });
            cv.shade(text.rect(), *clip, |x, y| {
                let a = text.at(x, y);
                (a != 0).then_some((color::WHITE, a))
            });
        }
    }
}

/// A gauge's name, as the menu writes it.
fn gauge_name(kind: GaugeKind) -> &'static str {
    match kind {
        GaugeKind::Boost => "BOOST",
        GaugeKind::OilTemp => "OIL TEMP",
        GaugeKind::Tach => "TACHOMETER",
        GaugeKind::Coolant => "COOLANT TEMP",
        GaugeKind::IntakeTemp => "INTAKE TEMP",
        GaugeKind::Mixture => "AFM",
    }
}

/// The text on `item`'s row.
fn label(item: MenuItem) -> &'static str {
    match item {
        MenuItem::Active => "ACTIVE",
        MenuItem::HotSwap => "HOT SWAP",
        MenuItem::Brightness => "BRIGHTNESS",
        MenuItem::AutoDim => "AUTO DIM",
        MenuItem::ShiftShow => "SHIFT SHOW",
        MenuItem::Demo => "DEMO",
        MenuItem::PickActive(kind) | MenuItem::PickHotSwap(Some(kind)) => gauge_name(kind),
        MenuItem::PickHotSwap(None) => "NONE",
    }
}

/// The word in a header.
fn word(header: Header) -> &'static str {
    match header {
        Header::Exit => "EXIT",
        Header::Back => "BACK",
    }
}

/// The value `item` shows beside the selector in `state`.
fn value(item: MenuItem, state: &State) -> &'static str {
    match item {
        MenuItem::Active => gauge_name(state.active),
        MenuItem::HotSwap => state.hot_swap.map_or("NONE", gauge_name),
        MenuItem::Brightness => state.brightness.label(),
        MenuItem::AutoDim => state.dimmed.label(),
        MenuItem::ShiftShow => match state.shift_show {
            ShiftShow::AllGauges => "ALL GAUGES",
            ShiftShow::TachOnly => "TACH ONLY",
            ShiftShow::Off => "OFF",
        },
        MenuItem::Demo if state.demo => "ON",
        MenuItem::Demo => "OFF",
        MenuItem::PickActive(_) | MenuItem::PickHotSwap(_) => "SELECT",
    }
}

/// Whether `item` is the current choice in `state`: a page opens with it in
/// the selector.
fn current(item: MenuItem, state: &State) -> bool {
    match item {
        MenuItem::PickActive(kind) => kind == state.active,
        MenuItem::PickHotSwap(kind) => kind == state.hot_swap,
        MenuItem::Active | MenuItem::HotSwap | MenuItem::Brightness | MenuItem::AutoDim | MenuItem::ShiftShow | MenuItem::Demo => false,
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

/// Opacity `dist` pixels inside a limit, fading over `len`. Past the fade it
/// skips the division, which on the ESP32-S3 is a library call: an
/// overflowing value asks this for every pixel it inks.
fn fade(dist: f32, len: f32) -> f32 {
    if dist >= len { 1.0 } else { (dist / len).clamp(0.0, 1.0) }
}

/// How far a value that scrolls `travel` pixels has scrolled `elapsed_ms`
/// after it showed: it holds VALUE_HOLD_MS at its start, moves out at
/// VALUE_SCROLL_PX_PER_S, holds at the far end, comes back as fast, and goes
/// round again.
fn scroll_at(elapsed_ms: u64, travel: i32) -> i32 {
    if travel <= 0 {
        return 0;
    }
    let move_ms = libm::ceilf(travel as f32 * 1000.0 / VALUE_SCROLL_PX_PER_S) as u64;
    let moved = |ms: u64| ((ms as f32 * VALUE_SCROLL_PX_PER_S / 1000.0) as i32).min(travel);
    let t = elapsed_ms % (2 * (VALUE_HOLD_MS + move_ms));
    if t < VALUE_HOLD_MS {
        0
    } else if t < VALUE_HOLD_MS + move_ms {
        moved(t - VALUE_HOLD_MS)
    } else if t < 2 * VALUE_HOLD_MS + move_ms {
        travel
    } else {
        travel - moved(t - 2 * VALUE_HOLD_MS - move_ms)
    }
}

/// The list sliding from one offset to another, from `start_ms`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Slide {
    from: f32,
    to: f32,
    start_ms: u64,
}

/// One page of the menu as shown: its header, and where its options are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Menu {
    page: &'static Page,
    header: Header,
    /// How far the list has moved up from having its first option in the
    /// selector, in pixels.
    offset: f32,
    /// A finger is dragging the list.
    held: bool,
    /// The list is sliding an option into the selector.
    slide: Option<Slide>,
    /// When the option in the selector settled there, once a tick has seen
    /// it: what the value's scroll runs from.
    settled_ms: Option<u64>,
    /// How far the value has scrolled left, in whole pixels.
    scroll: i32,
}

impl Menu {
    /// `page` as the first the menu shows, under EXIT.
    pub fn root(page: &'static Page, state: &State) -> Self {
        Self::new(page, state, Header::Exit)
    }

    /// `page` opened from another, under BACK.
    pub fn child(page: &'static Page, state: &State) -> Self {
        Self::new(page, state, Header::Back)
    }

    /// With the current choice in `state` in the selector, if the page has
    /// one; otherwise its first option.
    fn new(page: &'static Page, state: &State, header: Header) -> Self {
        let i = page.rows.iter().position(|&it| current(it, state)).unwrap_or(0);
        Self { page, header, offset: i as f32 * PITCH, held: false, slide: None, settled_ms: None, scroll: 0 }
    }

    pub fn page(&self) -> &'static Page {
        self.page
    }

    pub fn header(&self) -> Header {
        self.header
    }

    fn max_offset(&self) -> f32 {
        self.page.rows.len().saturating_sub(1) as f32 * PITCH
    }

    /// The option in the selector, or nearest it while the list moves.
    pub fn selected(&self) -> usize {
        (libm::roundf(self.offset / PITCH).max(0.0) as usize).min(self.page.rows.len().saturating_sub(1))
    }

    /// The option sitting still in the selector: none while a finger drags
    /// the list or it slides.
    pub fn settled(&self) -> Option<MenuItem> {
        (!self.held && self.slide.is_none()).then(|| self.page.rows[self.selected()])
    }

    /// Moves the list with a finger that moved `dy` pixels down (negative:
    /// up), stopping when the first or last option reaches the selector.
    pub fn drag(&mut self, dy: i32) {
        self.held = true;
        self.slide = None;
        self.restart_value();
        self.offset = (self.offset - dy as f32).clamp(0.0, self.max_offset());
    }

    /// The finger dragging the list has lifted: slides the option nearest
    /// the selector into it.
    pub fn release(&mut self, now_ms: u64) {
        if self.held {
            self.slide_to(self.selected(), now_ms);
        }
    }

    /// Starts sliding option `i` into the selector, taking [`SLIDE_MS`].
    pub fn slide_to(&mut self, i: usize, now_ms: u64) {
        self.held = false;
        self.restart_value();
        let to = i.min(self.page.rows.len().saturating_sub(1)) as f32 * PITCH;
        self.slide = (to != self.offset).then_some(Slide { from: self.offset, to, start_ms: now_ms });
    }

    /// Moves a slide on to where it is at `now_ms`, easing out as it ends,
    /// and scrolls the value `state` gives once an option has settled.
    pub fn tick(&mut self, now_ms: u64, state: &State) {
        if let Some(s) = self.slide {
            let t = now_ms.saturating_sub(s.start_ms) as f32 / SLIDE_MS as f32;
            if t >= 1.0 {
                self.offset = s.to;
                self.slide = None;
            } else {
                let rest = 1.0 - t;
                self.offset = s.from + (s.to - s.from) * (1.0 - rest * rest * rest);
            }
        }
        if let Some((v, _)) = self.placed_value(state) {
            let since = *self.settled_ms.get_or_insert(now_ms);
            self.scroll = scroll_at(now_ms.saturating_sub(since), v.travel);
        }
    }

    /// Puts the value back at its start, to scroll from there once an option
    /// has settled and the next tick sees it.
    pub fn restart_value(&mut self) {
        (self.settled_ms, self.scroll) = (None, 0);
    }

    /// The middle of option `i`'s row: exactly the selector's middle when
    /// it has settled there.
    fn row_y(&self, i: usize) -> f32 {
        CY + (i as f32 * PITCH - self.offset)
    }

    /// The rows between the limits. Nothing of the list is drawn outside them.
    fn view_rect(&self) -> Rect {
        Rect::new(0, libm::roundf(VIEW_TOP) as i32, crate::WIDTH as i32, libm::roundf(VIEW_BOTTOM) as i32)
    }

    /// Indices of the options at least partly between the limits.
    fn in_view(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.page.rows.len()).filter(|&i| {
            let y = self.row_y(i);
            y + SELECTOR_HALF_H > VIEW_TOP && y - SELECTOR_HALF_H < VIEW_BOTTOM
        })
    }

    /// How opaque the list is at height `y`, from 0 to 1: it fades into
    /// both limits, the same wherever it has moved to.
    fn opacity(&self, y: f32) -> f32 {
        fade(y - VIEW_TOP, FADE_LEN) * fade(VIEW_BOTTOM - y, FADE_LEN)
    }

    /// Every pixel the header draws on.
    fn header_rect(&self) -> Rect {
        Heading::new(self.header).rect()
    }

    /// The selector, sized to this page's labels.
    fn selector(&self) -> Selector {
        Selector::new(self.page)
    }

    /// Every pixel option `i`'s label draws on, between the limits.
    fn label_rect(&self, i: usize) -> Rect {
        let (x, y) = place(self.row_y(i));
        font::MENU.ink_rect(label(self.page.rows[i]), x, y, Align::Left).intersect(&self.view_rect())
    }

    /// The value beside the selector as placed in `state`, and its text, once
    /// an option has settled there.
    fn placed_value(&self, state: &State) -> Option<(Value, &'static str)> {
        let text = value(self.settled()?, state);
        Some((Value::new(text, &self.selector(), self.scroll), text))
    }

    /// Every pixel the value beside the selector draws on in `state`; nothing
    /// while no option has settled there.
    fn value_rect(&self, state: &State) -> Rect {
        self.placed_value(state).map_or(Rect::EMPTY, |(v, _)| v.rect)
    }

    /// The pixel at the middle of `target` as drawn in `state`, or `None` if
    /// a tap there wouldn't reach it: a row out of view or in the selector,
    /// or the value while no option has settled in the selector.
    pub fn button_center(&self, target: Target, state: &State) -> Option<(i32, i32)> {
        let middle = |r: Rect| ((r.x0 + r.x1) / 2, (r.y0 + r.y1) / 2);
        let center = match target {
            Target::Header => Some((CX as i32, HEADER_Y as i32)),
            Target::Value => self.placed_value(state).map(|(v, _)| middle(v.rect)),
            Target::Row(i) => (i < self.page.rows.len()).then(|| (middle(self.label_rect(i)).0, self.row_y(i) as i32)),
        };
        center.filter(|&(x, y)| self.hit_test(x, y) == Some(target))
    }

    /// What a tap at `(x, y)` lands on, if anything: everything above the
    /// list is the header. The selector's row is the value right of the
    /// selector once an option has settled there, and otherwise nothing, so a
    /// tap there never moves the list. Elsewhere it's the row (its full
    /// height, between the limits) that holds `y`.
    pub fn hit_test(&self, x: i32, y: i32) -> Option<Target> {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        if y < VIEW_TOP {
            return Some(Target::Header);
        }
        if y >= VIEW_BOTTOM {
            return None;
        }
        if (-PITCH / 2.0..PITCH / 2.0).contains(&(y - CY)) {
            return (self.settled().is_some() && x > self.selector().x1).then_some(Target::Value);
        }
        let i = libm::floorf((y - CY + self.offset) / PITCH + 0.5);
        (i >= 0.0 && (i as usize) < self.page.rows.len()).then_some(Target::Row(i as usize))
    }

    /// What to redraw to turn `old`, this page on screen as drawn in
    /// `old_state`, into this menu in `state`: where the value was and now is,
    /// and where each label was and now is if the list moved. Everywhere else
    /// is the same either way.
    pub fn changes(&self, old: &Menu, old_state: &State, state: &State) -> Rects {
        let mut rects = Rects::EMPTY;
        for (m, state) in [(old, old_state), (self, state)] {
            // A scrolling value leaves the labels be.
            if old.offset != self.offset {
                for i in m.in_view() {
                    rects.add(m.label_rect(i));
                }
            }
            rects.add(m.value_rect(state));
        }
        rects
    }

    /// Everywhere this menu draws in `state`: what to redraw when its page
    /// takes over the screen from another, or gives it up to one.
    pub fn drawn(&self, state: &State) -> Rects {
        let mut rects = Rects::EMPTY;
        rects.add(self.header_rect());
        rects.add(self.selector().bounds());
        for i in self.in_view() {
            rects.add(self.label_rect(i));
        }
        rects.add(self.value_rect(state));
        rects
    }

    /// Draws the selector, the header, the options and the value over the
    /// backdrop, clipped to `clips`, with the value `state` gives. `labels`
    /// keeps their text from one frame to the next.
    pub fn draw(&self, cv: &mut Canvas, labels: &mut Labels, state: &State, clips: &[Rect]) {
        let selector = self.selector();
        for &clip in clips {
            selector.draw(cv, clip);
        }
        Heading::new(self.header).draw(cv, labels, clips);
        for i in self.in_view() {
            let bounds = self.label_rect(i);
            if clips.iter().any(|c| c.intersects(&bounds)) {
                let (x, y) = place(self.row_y(i));
                let text = Placed { mask: labels.get(label(self.page.rows[i])), x, y };
                for clip in clips {
                    self.draw_label(cv, &selector, &text, clip.intersect(&bounds));
                }
            }
        }
        if let Some((v, text)) = self.placed_value(state)
            && clips.iter().any(|c| c.intersects(&v.rect))
        {
            let text = Placed { mask: labels.get(text), x: v.text_x, y: v.baseline };
            for clip in clips {
                Self::draw_value(cv, &v, &text, clip.intersect(&v.rect));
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

    /// An option's label: white, but black where the selector is under it.
    fn draw_label(&self, cv: &mut Canvas, selector: &Selector, text: &Placed, clip: Rect) {
        let mut fade = self.row_fade();
        cv.shade(text.rect(), clip, |x, y| {
            let a = text.at(x, y) as u32;
            (a != 0).then(|| {
                let ink = color::blend(color::WHITE, color::BLACK, selector.covers(x, y));
                (ink, ((a * fade(y)) >> 8) as u8)
            })
        });
    }

    /// The value beside the selector: white, fading towards both ends of its
    /// space when it overflows.
    fn draw_value(cv: &mut Canvas, v: &Value, text: &Placed, clip: Rect) {
        cv.shade(text.rect(), clip, |x, y| {
            let a = text.at(x, y) as u32;
            (a != 0).then(|| (color::WHITE, ((a * (v.opacity(x) * 256.0 + 0.5) as u32) >> 8) as u8))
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
    use crate::shift::ShiftShow;
    use GaugeKind::*;
    // Explicit, over the glob import: `MenuItem::Brightness` shares the name.
    use crate::brightness::{Brightness, level};
    use MenuItem::*;

    const SIXTY: Brightness = level(60);
    const THIRTY: Brightness = level(30);

    /// More options than fit, to exercise scrolling.
    static LONG: Page = Page {
        rows: &[
            PickActive(Boost),
            PickActive(OilTemp),
            PickActive(Coolant),
            PickActive(Tach),
            PickHotSwap(None),
            PickHotSwap(Some(Boost)),
            PickHotSwap(Some(OilTemp)),
            PickHotSwap(Some(Tach)),
        ],
    };

    fn st(active: GaugeKind) -> State {
        State { active, hot_swap: None, demo: false, shift_show: ShiftShow::default(), brightness: SIXTY, dimmed: THIRTY }
    }

    /// `page` under BACK with option `i` settled in the selector.
    fn at(page: &'static Page, i: usize) -> Menu {
        let mut m = Menu::child(page, &st(Boost));
        m.offset = i as f32 * PITCH;
        m
    }

    /// The menu with its list `offset` pixels up, held by a finger.
    fn held_at(page: &'static Page, offset: f32) -> Menu {
        let mut m = at(page, 0);
        m.drag(-offset as i32);
        m
    }

    /// Every page the menu shows.
    const PAGES: [&Page; 3] = [&MAIN, &ACTIVE_GAUGES, &HOT_SWAP_GAUGES];

    /// Every value `page` can show beside its selector, whatever the state.
    fn values_on(page: &Page) -> Vec<&'static str> {
        let mut values = Vec::new();
        if page.row(MenuItem::Brightness).is_some() {
            values.extend((0..=100).map(|pct| value(MenuItem::Brightness, &State { brightness: level(pct), ..st(Boost) })));
        }
        for active in GaugeKind::ALL {
            for hot_swap in core::iter::once(None).chain(GaugeKind::ALL.map(Some)) {
                for demo in [false, true] {
                    for shift_show in ShiftShow::ALL {
                        let state = State { active, hot_swap, demo, shift_show, brightness: SIXTY, dimmed: THIRTY };
                        for &item in page.rows {
                            let text = value(item, &state);
                            if !values.contains(&text) {
                                values.push(text);
                            }
                        }
                    }
                }
            }
        }
        values
    }

    #[test]
    fn the_pages() {
        assert_eq!(MAIN.rows, [Active, HotSwap, MenuItem::Brightness, AutoDim, MenuItem::ShiftShow, Demo]);
        assert_eq!(ACTIVE_GAUGES.rows, [PickActive(Boost), PickActive(OilTemp), PickActive(Coolant), PickActive(IntakeTemp), PickActive(Mixture), PickActive(Tach)]);
        assert_eq!(HOT_SWAP_GAUGES.rows, [PickHotSwap(None), PickHotSwap(Some(Boost)), PickHotSwap(Some(OilTemp)), PickHotSwap(Some(Coolant)), PickHotSwap(Some(IntakeTemp)), PickHotSwap(Some(Mixture)), PickHotSwap(Some(Tach))]);
        assert_eq!(MAIN.rows.iter().map(|&it| label(it)).collect::<Vec<_>>(), ["ACTIVE", "HOT SWAP", "BRIGHTNESS", "AUTO DIM", "SHIFT SHOW", "DEMO"]);
        assert_eq!([label(PickActive(Coolant)), label(PickHotSwap(None)), label(PickHotSwap(Some(Tach)))], ["COOLANT TEMP", "NONE", "TACHOMETER"]);
        assert_eq!([word(Header::Exit), word(Header::Back)], ["EXIT", "BACK"]);
        for kind in GaugeKind::ALL {
            assert!(ACTIVE_GAUGES.row(PickActive(kind)).is_some() && HOT_SWAP_GAUGES.row(PickHotSwap(Some(kind))).is_some(), "{kind:?}");
        }
    }

    #[test]
    fn the_values() {
        let s = State { active: OilTemp, hot_swap: None, demo: false, shift_show: ShiftShow::AllGauges, brightness: SIXTY, dimmed: THIRTY };
        assert_eq!([value(Active, &s), value(HotSwap, &s), value(MenuItem::ShiftShow, &s), value(Demo, &s)], ["OIL TEMP", "NONE", "ALL GAUGES", "OFF"]);
        let s = State { active: Tach, hot_swap: Some(Coolant), demo: true, shift_show: ShiftShow::TachOnly, brightness: SIXTY, dimmed: THIRTY };
        assert_eq!([value(Active, &s), value(HotSwap, &s), value(MenuItem::ShiftShow, &s), value(Demo, &s)], ["TACHOMETER", "COOLANT TEMP", "TACH ONLY", "ON"]);
        let s = State { shift_show: ShiftShow::Off, ..s };
        assert_eq!(value(MenuItem::ShiftShow, &s), "OFF");
        assert_eq!([value(MenuItem::Brightness, &s), value(AutoDim, &s)], ["60%", "30%"]);
        assert_eq!([value(PickActive(Boost), &s), value(PickHotSwap(None), &s)], ["SELECT", "SELECT"]);
    }

    #[test]
    fn pages_open_on_the_current_choice() {
        let m = Menu::root(&MAIN, &st(Tach));
        assert_eq!((m.header(), m.settled()), (Header::Exit, Some(Active)));
        for kind in GaugeKind::ALL {
            let m = Menu::child(&ACTIVE_GAUGES, &st(kind));
            assert_eq!((m.header(), m.settled()), (Header::Back, Some(PickActive(kind))));
            assert_eq!(m.row_y(m.selected()), CY);
        }
        for hot_swap in core::iter::once(None).chain(GaugeKind::ALL.map(Some)) {
            let m = Menu::child(&HOT_SWAP_GAUGES, &State { hot_swap, ..st(Boost) });
            assert_eq!(m.settled(), Some(PickHotSwap(hot_swap)));
        }
    }

    #[test]
    fn dragging_moves_the_list_between_hard_stops() {
        let mut m = at(&LONG, 0);
        // Pulling down with the first option in the selector goes nowhere.
        m.drag(50);
        assert_eq!(m.offset, 0.0);
        // Pushing up follows the finger, with no option settled meanwhile...
        m.drag(-40);
        assert_eq!((m.offset, m.selected(), m.settled()), (40.0, 1, None));
        // ...until the last option reaches the selector.
        m.drag(-10_000);
        assert_eq!(m.selected(), LONG.rows.len() - 1);
        assert_eq!(m.row_y(m.selected()), CY);
        m.drag(10_000);
        assert_eq!(m.offset, 0.0);
    }

    #[test]
    fn lifting_slides_the_nearest_option_in() {
        for (moved, nearest) in [(0.6, 1), (0.4, 0), (2.45, 2)] {
            let mut m = held_at(&LONG, moved * PITCH);
            let from = m.offset;
            m.release(1_000);
            assert_eq!(m.settled(), None, "still sliding");
            // Eased: more than halfway there at half the time.
            m.tick(1_000 + SLIDE_MS / 2, &st(Boost));
            let to = nearest as f32 * PITCH;
            assert!((m.offset - to).abs() < (from - to).abs() / 2.0, "{} from {from} to {to}", m.offset);
            assert_eq!(m.settled(), None);
            m.tick(1_000 + SLIDE_MS, &st(Boost));
            assert_eq!((m.offset, m.settled()), (to, Some(LONG.rows[nearest])));
        }
        // Lifting with an option already in the selector starts nothing.
        let mut m = at(&LONG, 2);
        m.drag(0);
        m.release(0);
        assert_eq!(m.settled(), Some(LONG.rows[2]));
    }

    #[test]
    fn hit_testing() {
        let m = at(&LONG, 2);
        let s = m.selector();
        let (cy, below) = (CY as i32, (CY + PITCH) as i32);
        // Above the list, all the way across, is the header.
        for x in [2, CX as i32, crate::WIDTH as i32 - 3] {
            assert_eq!(m.hit_test(x, 2, ), Some(Target::Header));
            assert_eq!(m.hit_test(x, VIEW_TOP as i32 - 1), Some(Target::Header));
        }
        // Right of the selector is the value; the selector itself is nothing.
        assert_eq!(m.hit_test(s.x1 as i32 + 2, cy), Some(Target::Value));
        assert_eq!(m.hit_test(crate::px_i(440.0), cy - crate::px_i(30.0)), Some(Target::Value));
        assert_eq!(m.hit_test(s.x1 as i32 - 2, cy), None);
        assert_eq!(m.hit_test(2, cy), None);
        // The rows above and below, across their full width.
        assert_eq!(m.hit_test(crate::px_i(440.0), below), Some(Target::Row(3)));
        assert_eq!(m.hit_test(2, (CY - PITCH) as i32), Some(Target::Row(1)));
        // Where the selector's row meets the next.
        assert_eq!(m.hit_test(2, (CY + PITCH / 2.0) as i32 - 1), None);
        assert_eq!(m.hit_test(2, (CY + PITCH / 2.0 + 0.5) as i32), Some(Target::Row(3)));
        // While the list moves, the selector's row is nothing, across its width.
        let moving = held_at(&LONG, 2.0 * PITCH + 10.0);
        for x in [2, s.x1 as i32 + 2, crate::px_i(440.0)] {
            assert_eq!(moving.hit_test(x, cy), None);
        }
        // Below the last option, nothing.
        let last = at(&MAIN, MAIN.rows.len() - 1);
        assert_eq!(last.hit_test(CX as i32, below), None);
        assert_eq!(last.hit_test(CX as i32, VIEW_BOTTOM as i32 + 1), None);
    }

    #[test]
    fn tap_areas_meet_with_no_gap() {
        // Down a column, every pixel from the top limit to the last option's
        // bottom, but for the selector's row, hits a row, in list order, at
        // any offset. (Above the first option there's nothing to hit.) An
        // option sitting exactly in the selector is never hit.
        for (offset, in_selector) in [(0.0, Some(0)), (0.3 * PITCH, None), (2.5 * PITCH, None), (5.0 * PITCH, Some(5))] {
            let m = Menu { offset, held: true, ..at(&LONG, 0) };
            let band = (CY - PITCH / 2.0)..(CY + PITCH / 2.0);
            let ys = (libm::ceilf(VIEW_TOP) as i32..VIEW_BOTTOM as i32).filter(|&y| !band.contains(&(y as f32 + 0.5)));
            let hits = ys.map(|y| (y, m.hit_test(crate::px_i(120.0), y))).skip_while(|(_, hit)| hit.is_none());
            let mut rows: Vec<usize> = hits
                .map(|(y, hit)| match hit {
                    Some(Target::Row(i)) => i,
                    other => panic!("{other:?} at y = {y}, offset {offset}"),
                })
                .collect();
            rows.dedup();
            let expected: Vec<usize> = (rows[0]..=*rows.last().unwrap()).filter(|&i| Some(i) != in_selector).collect();
            assert_eq!(rows, expected, "offset {offset}");
            assert!(in_selector.is_none_or(|i| !rows.contains(&i)));
        }
    }

    #[test]
    fn options_fade_the_same_into_both_limits() {
        // Fully faded at each limit, unfaded from FADE_LEN inside it, and the
        // same in between at the top and bottom.
        let m = at(&LONG, 0);
        assert_eq!((m.opacity(VIEW_TOP), m.opacity(VIEW_BOTTOM)), (0.0, 0.0));
        let past = FADE_LEN + 0.5;
        assert_eq!((m.opacity(VIEW_TOP + past), m.opacity(VIEW_BOTTOM - past), m.opacity(CY)), (1.0, 1.0, 1.0));
        for d in (0..=FADE_LEN as i32).map(|d| d as f32 + 0.5) {
            let (top, bottom) = (m.opacity(VIEW_TOP + d), m.opacity(VIEW_BOTTOM - d));
            assert!((top - bottom).abs() < 1e-4 && top > 0.0, "{d}: {top} at the top, {bottom} at the bottom");
        }
        // And the same wherever the list is, at rest or moving, on any page:
        // each option fades just as the one before it did as it passes the
        // same place.
        let others = [held_at(&LONG, PITCH / 3.0), at(&LONG, 4), at(&LONG, LONG.rows.len() - 1), Menu::root(&MAIN, &st(Boost)), at(&MAIN, 2)];
        for y in (0..crate::HEIGHT as i32).map(|y| y as f32 + 0.5) {
            for other in &others {
                assert_eq!(other.opacity(y), m.opacity(y), "{y}");
            }
        }
        // The main page opens with the first option in the selector and the
        // next two, HOT SWAP and BRIGHTNESS, where a tap reaches them. The
        // rest, the least used, need a drag.
        let m = Menu::root(&MAIN, &st(Boost));
        assert_eq!(m.row_y(0), CY);
        assert!((1..3).all(|i| m.button_center(Target::Row(i), &st(Boost)).is_some()));
        assert!(m.button_center(Target::Row(3), &st(Boost)).is_none());
    }

    #[test]
    fn the_selector_runs_square_off_the_left_edge_and_holds_its_pages_labels() {
        let (w, h) = (crate::WIDTH, crate::HEIGHT);
        let (text_x, baseline) = place(CY);
        for page in PAGES {
            let mut fb = alloc::vec![color::BLACK; w * h];
            let mut cv = Canvas::new(&mut fb, w, h);
            draw_backdrop(&mut cv);
            let s = Selector::new(page);
            s.draw(&mut cv, SCREEN);
            // Solid from the screen's edge to where its slanted end begins, at
            // full height on every row it covers completely: no rounding at the
            // left. And nothing past its end.
            let rows = libm::ceilf(CY - SELECTOR_HALF_H) as i32..libm::floorf(CY + SELECTOR_HALF_H) as i32;
            assert!(rows.len() as f32 >= 2.0 * SELECTOR_HALF_H - 1.0);
            for y in rows.clone() {
                for x in 0..libm::floorf(s.straight_to()) as i32 {
                    assert_eq!(cv.get(x, y), SELECTOR, "{page:?}: ({x}, {y})");
                }
                assert_eq!(cv.get(libm::ceilf(s.x1) as i32 + 1, y), color::BLACK, "{page:?}: past its end at {y}");
            }
            // Its end is a straight edge leaning right: away from the corners,
            // each row reaches SLANT pixels further right than the one below.
            let reach = |y: i32| (0..w as i32).rev().find(|&x| cv.get(x, y) == SELECTOR).unwrap() as f32;
            let (above, below) = (CY as i32 - px(10.0) as i32, CY as i32 + px(10.0) as i32);
            let lean = (reach(above) - reach(below)) / (below - above) as f32;
            assert!((lean - SLANT).abs() < 0.1, "{page:?}: leans {lean} px per row");
            assert!(reach(rows.start) > reach(rows.end - 1), "{page:?}: longer on top");
            // The edge crosses the middle SELECTOR_GAP past the page's longest label.
            let longest = page.rows.iter().map(|&it| font::MENU.ink_rect(label(it), text_x, baseline, Align::Left).x1).max().unwrap();
            assert!((s.top_x - SLANT * SELECTOR_HALF_H - (longest as f32 + SELECTOR_GAP)).abs() < 1e-3, "{page:?}");
            // Both right corners are rounded, the sharper top one with the smaller
            // radius, so each rounding starts as far from its corner.
            let (top, bottom) = (s.top, s.bottom);
            assert!(0.0 < top.2 && top.2 < bottom.2, "radii {} and {}", top.2, bottom.2);
            let bottom_corner_x = s.top_x - 2.0 * SELECTOR_HALF_H * SLANT;
            assert!(((s.top_x - top.0) - (bottom_corner_x - bottom.0)).abs() < 1e-3);
            assert!(s.covers(s.top_x - 0.5, CY - SELECTOR_HALF_H + 0.5) < 128, "the top corner is cut");
            assert!(s.covers(bottom_corner_x - 0.5, CY + SELECTOR_HALF_H - 0.5) < 255, "the bottom corner is cut");
            // Its end stays well inside the panel.
            let r = w.min(h) as f32 / 2.0 - px(4.0);
            assert!(libm::hypotf(s.x1 - CX, SELECTOR_HALF_H) < r, "{page:?}");
        }
    }

    #[test]
    fn the_backdrop_leaves_the_selector_to_the_page() {
        // The backdrop is only the dimmed screen and the header's line: the
        // selector's band shows the dimmed screen, up to the panel's edge.
        let (w, h) = (crate::WIDTH, crate::HEIGHT);
        let mut fb = alloc::vec![color::WHITE; w * h];
        let mut cv = Canvas::new(&mut fb, w, h);
        draw_backdrop(&mut cv);
        let dimmed = cv.get(0, 0);
        assert_ne!(dimmed, SELECTOR);
        for x in 0..w as i32 {
            assert_eq!(cv.get(x, CY as i32), dimmed, "({x}, {CY})");
        }
    }

    #[test]
    fn labels_turn_black_inside_the_selector() {
        // Partway through a slide, with labels across the selector's edges.
        let (w, h) = (crate::WIDTH, crate::HEIGHT);
        let s = Selector::new(&ACTIVE_GAUGES);
        for offset in [0.4 * PITCH, 0.6 * PITCH, 1.2 * PITCH] {
            let m = held_at(&ACTIVE_GAUGES, offset);
            let mut fb = alloc::vec![color::BLACK; w * h];
            let mut cv = Canvas::new(&mut fb, w, h);
            draw_backdrop(&mut cv);
            let mut labels = Labels::new();
            m.draw(&mut cv, &mut labels, &st(Boost), &[SCREEN]);
            // Each label's fully inked pixels: black on the selector, white off it.
            let (mut black, mut white) = (0, 0);
            for i in m.in_view() {
                let (x0, y0) = place(m.row_y(i));
                let mask = labels.get(label(ACTIVE_GAUGES.rows[i]));
                let text = Placed { mask, x: x0, y: y0 };
                let r = text.rect();
                for y in r.y0..r.y1 {
                    for x in r.x0..r.x1 {
                        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                        if text.at(fx, fy) != 255 || m.opacity(fy) != 1.0 {
                            continue;
                        }
                        match s.covers(fx, fy) {
                            255 => {
                                assert_eq!(cv.get(x, y), color::BLACK, "({x}, {y}) at offset {offset}");
                                black += 1;
                            }
                            0 => {
                                assert_eq!(cv.get(x, y), color::WHITE, "({x}, {y}) at offset {offset}");
                                white += 1;
                            }
                            _ => {}
                        }
                    }
                }
            }
            assert!(black > 0 && white > 0, "offset {offset}: {black} black, {white} white");
        }
    }

    #[test]
    fn draws_only_between_the_limits_and_the_header() {
        // Moved so an option straddles first the top limit, then the bottom,
        // drawn over the backdrop: rows past the limits show only the
        // backdrop, but for the header, while the rows just inside them show
        // the option, faded.
        let (w, h) = (crate::WIDTH, crate::HEIGHT);
        let mut fb = alloc::vec![color::WHITE; w * h];
        let mut cv = Canvas::new(&mut fb, w, h);
        draw_backdrop(&mut cv);
        let backdrop = cv.pixels().to_vec();
        let view = held_at(&LONG, 0.0).view_rect();
        for (offset, inside) in [(CY + 4.0 * PITCH - VIEW_TOP, view.y0 + 1), (CY + 6.0 * PITCH - VIEW_BOTTOM, view.y1 - 2)] {
            cv.copy_rect_from(&backdrop, SCREEN);
            let m = held_at(&LONG, offset);
            m.draw(&mut cv, &mut Labels::new(), &st(OilTemp), &[SCREEN]);
            let head = m.header_rect();
            for y in (0..h as i32).filter(|&y| y < view.y0 || y >= view.y1) {
                for x in (0..w as i32).filter(|&x| !head.contains(x, y)) {
                    assert_eq!(cv.get(x, y), backdrop[y as usize * w + x as usize], "({x}, {y})");
                }
            }
            assert!((0..w as i32).any(|x| cv.get(x, inside) != backdrop[inside as usize * w + x as usize]), "nothing at {inside}");
            assert!(m.opacity(inside as f32 + 0.5) < 0.95, "unfaded at {inside}");
        }
    }

    #[test]
    fn cached_labels_land_where_the_font_draws_them() {
        let (w, h) = (crate::WIDTH, crate::HEIGHT);
        let mut checked = Vec::new();
        // Every page with each of its options in turn in the selector: between
        // them, every label shows clear of the selector and the fades.
        for page in PAGES {
            for sel in 0..page.rows.len() {
                let m = at(page, sel);
                let s = st(Boost);
                let draw = |labels: &mut Labels| {
                    let mut fb = alloc::vec![color::BLACK; w * h];
                    m.draw(&mut Canvas::new(&mut fb, w, h), labels, &s, &[SCREEN]);
                    fb
                };
                // Drawing from a warm cache gives the same as from a cold one.
                let mut labels = Labels::new();
                let cold = draw(&mut labels);
                let warm = draw(&mut labels);
                assert!(cold == warm, "{page:?} at {sel}");
                for i in m.in_view().filter(|&i| i != sel) {
                    let item = page.rows[i];
                    let (x, y) = place(m.row_y(i));
                    let ink = font::MENU.ink_rect(label(item), x, y, Align::Left);
                    // (Drawn at full strength: the fade, out of 256, is 256.)
                    let opaque = (ink.y0..ink.y1).all(|y| (m.opacity(y as f32 + 0.5) * 256.0 + 0.5) as u32 == 256);
                    if ink.y0 < m.view_rect().y0 || ink.y1 > m.view_rect().y1 || !opaque {
                        continue;
                    }
                    let mut fb = alloc::vec![color::BLACK; w * h];
                    let mut cv = Canvas::new(&mut fb, w, h);
                    let ink = font::MENU.draw(&mut cv, label(item), x, y, Align::Left, color::WHITE, SCREEN);
                    let glyphs: Vec<Rect> = font::MENU.glyph_rects(label(item), x, y, Align::Left).collect();
                    let channels = |c: Color| [c >> 11, (c >> 5) & 0x3F, c & 0x1F];
                    for y in ink.y0..ink.y1 {
                        for x in ink.x0..ink.x1 {
                            let (cached, drawn) = (warm[y as usize * w + x as usize], cv.get(x, y));
                            if glyphs.iter().filter(|g| g.contains(x, y)).count() > 1 {
                                // Where two glyphs overlap (as in LA or TA), the
                                // cached mask combines their coverage and blends
                                // once, while draw blends each glyph in turn: the
                                // two can round one step apart.
                                let close = channels(cached).iter().zip(channels(drawn)).all(|(a, b)| a.abs_diff(b) <= 1);
                                assert!(close, "{item:?} at ({x}, {y}), {sel} selected: {cached:04x} vs {drawn:04x}");
                            } else {
                                assert_eq!(cached, drawn, "{item:?} at ({x}, {y}), {sel} selected");
                            }
                        }
                    }
                    checked.push(item);
                }
            }
        }
        for page in PAGES {
            for &item in page.rows {
                assert!(checked.contains(&item), "{item:?}'s label was never checked");
            }
        }
    }

    #[test]
    fn headers_sit_centered_above_the_list() {
        let (w, h) = (crate::WIDTH, crate::HEIGHT);
        for header in [Header::Exit, Header::Back] {
            let m = Menu { header, ..at(&MAIN, 0) };
            let mut fb = alloc::vec![color::BLACK; w * h];
            m.draw(&mut Canvas::new(&mut fb, w, h), &mut Labels::new(), &st(Boost), &[SCREEN]);
            // Everything drawn above the list is the header, inside its rect.
            let head = m.header_rect();
            let mut ink = Rect::EMPTY;
            for y in 0..VIEW_TOP as i32 {
                for x in 0..w as i32 {
                    if fb[y as usize * w + x as usize] != color::BLACK {
                        assert!(head.contains(x, y), "{header:?}: ({x}, {y}) outside the header");
                        ink = ink.union(&Rect::new(x, y, x + 1, y + 1));
                    }
                }
            }
            // Centered across the panel, and up and down on HEADER_Y; about a
            // capital tall, above the line, and inside the panel.
            assert!(((ink.x0 + ink.x1) / 2 - CX as i32).abs() <= 1, "{header:?}: {ink:?}");
            assert!((ink.height() - font::MENU.cap_height).abs() <= 2, "{header:?}: {ink:?}");
            // Within 2 px: its baseline drops HEADER_Y's fraction to land on a
            // whole pixel, and the letters' anti-aliased top edge adds a row.
            let mid = (ink.y0 + ink.y1) as f32 / 2.0;
            assert!((mid - HEADER_Y).abs() <= 2.0, "{header:?}: {ink:?} not centered on {HEADER_Y}");
            assert!(head.y1 <= rule_rect().y0, "{header:?}: {head:?}");
            let r = w.min(h) as f32 / 2.0 - px(4.0);
            for (x, y) in [(head.x0, head.y0), (head.x1, head.y0), (head.x0, head.y1), (head.x1, head.y1)] {
                assert!(libm::hypotf(x as f32 - CX, y as f32 - CY) < r, "{header:?}: ({x}, {y})");
            }
        }
    }

    #[test]
    fn a_line_marks_where_the_header_ends_and_the_list_begins() {
        let (w, h) = (crate::WIDTH, crate::HEIGHT);
        let mut fb = alloc::vec![color::BLACK; w * h];
        let mut cv = Canvas::new(&mut fb, w, h);
        draw_backdrop(&mut cv);
        // Thin, in the selector's color, right across, and nothing else
        // around it.
        let line = rule_rect();
        assert!((line.height() as f32 - RULE_W).abs() <= 0.5, "{line:?}");
        for y in line.y0 - 2..line.y1 + 2 {
            for x in [0, CX as i32, w as i32 - 1] {
                assert_eq!(cv.get(x, y) == SELECTOR, line.contains(x, y), "({x}, {y})");
            }
        }
        // Taps on it go to the header, and just below it to the list, which
        // is drawn only below it.
        let m = at(&LONG, 2);
        assert_eq!(m.hit_test(CX as i32, line.y1 - 1), Some(Target::Header));
        assert_ne!(m.hit_test(CX as i32, line.y1), Some(Target::Header));
        assert_eq!(m.view_rect().y0, line.y1);
        // Clear of both headers' letters.
        for header in [Header::Exit, Header::Back] {
            let head = Heading::new(header).rect();
            assert!(line.y0 - head.y1 >= crate::px_i(6.0), "{header:?}: {head:?} and {line:?}");
        }
    }

    #[test]
    fn text_starts_20_px_from_the_panel_edge_on_the_selector_row() {
        let (text_x, _) = place(CY);
        assert!((text_x as f32 - px(20.0)).abs() <= 1.0, "labels start at {text_x}");
    }

    #[test]
    fn values_center_between_the_selector_and_the_panels_edge() {
        // Every value a page shows, the longest gauge names included (but two,
        // below), fits centered between its selector's end and the panel's edge, at least
        // VALUE_MARGIN from each. Starting right of the selector's rightmost
        // point, it shares no column with it, and a tap anywhere on the value
        // reaches it.
        let edge = crate::WIDTH as f32;
        for page in PAGES {
            let s = Selector::new(page);
            let middle = (s.x1 + edge) / 2.0;
            for text in values_on(page) {
                let v = Value::new(text, &s, 0);
                // BRIGHTNESS lengthens the main page's selector. Rather than
                // shorten the label or the gauges' names, the two longest
                // fade there as values too long to fit.
                if core::ptr::eq(page, &MAIN) && ["COOLANT TEMP", "TACHOMETER"].contains(&text) {
                    assert!(v.gone.is_some());
                    continue;
                }
                assert_eq!(v.gone, None, "{page:?}: {text}");
                let ink_middle = (v.rect.x0 + v.rect.x1) as f32 / 2.0;
                assert!((ink_middle - middle).abs() <= 0.5, "{text}: {:?} centered on {ink_middle}, not {middle}", v.rect);
                assert!(v.rect.x0 as f32 >= s.x1 + VALUE_MARGIN, "{text}: {:?} vs the selector's end {}", v.rect, s.x1);
                assert!(v.rect.x1 as f32 <= edge - VALUE_MARGIN, "{text}: {:?} vs the panel's edge", v.rect);
            }
        }
    }

    /// A value too long for its space starts VALUE_MARGIN past the selector
    /// and, wherever it has scrolled to, fades out over VALUE_MARGIN at each
    /// end: gone at the selector's rightmost point and 10 px from the panel's
    /// edge, where it is cut off. The fades are the same however far it
    /// overflows.
    #[test]
    fn overflowing_values_fade_alike_at_both_ends() {
        let s = Selector::new(&MAIN);
        let (left_gone, right_gone) = (s.x1, crate::WIDTH as f32 - px(10.0));
        let long = |scroll| Value::new("TIRE PRESSURES AND TEMPS", &s, scroll);
        let coolant = |scroll| Value::new("COOLANT TEMP", &s, scroll); // only just too long
        assert_eq!(coolant(0).rect.x0, libm::ceilf(s.x1 + VALUE_MARGIN) as i32, "{:?}", coolant(0).rect);
        assert_eq!(long(0).rect.x0, coolant(0).rect.x0);
        for scroll in [0, 1, 7, 20, i32::MAX] {
            for v in [long(scroll), coolant(scroll)] {
                assert_eq!((v.opacity(left_gone), v.opacity(right_gone)), (0.0, 0.0), "scrolled {scroll}");
                assert_eq!(v.opacity(left_gone + VALUE_MARGIN + 0.5), 1.0, "scrolled {scroll}");
                assert_eq!(v.opacity(right_gone - VALUE_MARGIN - 0.5), 1.0, "scrolled {scroll}");
                assert!(v.rect.x0 >= libm::ceilf(left_gone) as i32 && v.rect.x1 <= libm::roundf(right_gone) as i32, "{:?}", v.rect);
            }
            for x in (0..crate::WIDTH).map(|x| x as f32 + 0.5) {
                assert_eq!(long(scroll).opacity(x), coolant(scroll).opacity(x), "at {x}, scrolled {scroll}");
            }
        }
        // A value that fits neither fades nor scrolls.
        let short = |scroll| Value::new("ON", &s, scroll);
        assert_eq!((short(0).travel, short(9).rect), (0, short(0).rect));
        assert_eq!((short(0).opacity(left_gone), short(0).opacity(right_gone)), (1.0, 1.0));
    }

    /// A value too long for its space scrolls left until its end has come out
    /// of the fade, and no further.
    #[test]
    fn long_values_scroll_until_their_end_shows_in_full() {
        let s = Selector::new(&MAIN);
        let opaque = crate::WIDTH as f32 - px(10.0) - VALUE_MARGIN;
        for text in ["COOLANT TEMP", "TIRE PRESSURES AND TEMPS"] {
            let home = Value::new(text, &s, 0);
            assert!(home.travel > 0, "{text}");
            assert_eq!(Value::new(text, &s, 5).text_x, home.text_x - 5, "{text}");
            let far = Value::new(text, &s, i32::MAX);
            assert_eq!(far.text_x, home.text_x - home.travel, "{text}");
            let end = font::MENU.ink_rect(text, far.text_x, far.baseline, Align::Left).x1;
            assert!(end as f32 <= opaque && end as f32 > opaque - 1.0, "{text} ends at {end}, opaque to {opaque}");
            assert_eq!(far.rect.x1, end, "{text}: not cut off");
        }
    }

    /// The scroll holds at the start for VALUE_HOLD_MS, moves out to the far
    /// end at VALUE_SCROLL_PX_PER_S, holds there as long, comes back as fast,
    /// and goes round again; never more than a pixel a frame at 30 fps.
    #[test]
    fn the_scroll_holds_at_each_end_and_moves_a_pixel_a_frame() {
        assert!((0..20_000).all(|t| scroll_at(t, 0) == 0), "a value that fits never moves");
        let travel = 32;
        let at = |t| scroll_at(t, travel);
        let (hold, move_ms) = (VALUE_HOLD_MS, (travel as f32 * 1000.0 / VALUE_SCROLL_PX_PER_S) as u64);
        assert!((0..=hold).all(|t| at(t) == 0), "held at the start");
        let out = (hold..20_000).find(|&t| at(t) == travel).unwrap();
        assert!(out.abs_diff(hold + move_ms) <= 1, "out at {out}, not {}", hold + move_ms);
        assert!((out..out + hold).all(|t| at(t) == travel), "held at the far end");
        let back = (out..20_000).find(|&t| at(t) == 0).unwrap();
        assert!(back.abs_diff(out + hold + move_ms) <= 1, "back at {back}, not {}", out + hold + move_ms);
        assert!((back..back + hold).all(|t| at(t) == 0), "held at the start again");
        let cycle = (back..20_000).find(|&t| at(t) == travel).unwrap() - out;
        assert!((0..cycle).all(|t| at(t + cycle) == at(t)), "round again every {cycle} ms");
        assert!((0..cycle).all(|t| (0..=travel).contains(&at(t)) && at(t + 33).abs_diff(at(t)) <= 1));
    }

    /// Once an option has settled in the selector, a value too long for its
    /// space holds, then scrolls; each step redraws only where it was and is.
    /// It starts over each time an option settles.
    #[test]
    fn the_value_scrolls_once_settled_and_starts_over_after_a_slide() {
        let s = st(Coolant);
        let mut m = Menu::root(&MAIN, &s); // ACTIVE: COOLANT TEMP, too long here
        let text_x = |m: &Menu| m.placed_value(&s).unwrap().0.text_x;
        let home = text_x(&m);
        m.tick(1_000, &s);
        m.tick(1_000 + VALUE_HOLD_MS + 500, &s);
        assert!(text_x(&m) < home, "scrolled");
        let before = m;
        m.tick(1_000 + VALUE_HOLD_MS + 600, &s);
        let dirty = m.changes(&before, &s, &s);
        assert_eq!(dirty.as_slice(), &[before.value_rect(&s).union(&m.value_rect(&s))]);
        // Away and back: the value starts over, from where it was, and holds.
        let t = 1_000 + VALUE_HOLD_MS + 600;
        m.slide_to(1, t);
        m.tick(t + SLIDE_MS, &s);
        m.slide_to(0, t + SLIDE_MS);
        m.tick(t + SLIDE_MS + 10, &s);
        assert!(m.placed_value(&s).is_none(), "sliding");
        m.tick(t + 2 * SLIDE_MS, &s);
        assert_eq!(text_x(&m), home, "settled again");
        m.tick(t + 2 * SLIDE_MS + VALUE_HOLD_MS, &s);
        assert_eq!(text_x(&m), home, "held");
        m.tick(t + 2 * SLIDE_MS + VALUE_HOLD_MS + 500, &s);
        assert!(text_x(&m) < home, "scrolling again");
    }

    #[test]
    fn values_stay_inside_the_panel() {
        let r = crate::WIDTH.min(crate::HEIGHT) as f32 / 2.0 - px(4.0);
        for page in PAGES {
            let s = Selector::new(page);
            for text in values_on(page) {
                let b = Value::new(text, &s, 0).rect;
                for (x, y) in [(b.x0, b.y0), (b.x1, b.y0), (b.x0, b.y1), (b.x1, b.y1)] {
                    assert!(libm::hypotf(x as f32 - CX, y as f32 - CY) < r, "{text}: ({x}, {y})");
                }
            }
        }
    }

    #[test]
    fn the_value_shows_only_once_settled() {
        let s = st(Coolant);
        let m = Menu::child(&ACTIVE_GAUGES, &s);
        assert!(!m.value_rect(&s).is_empty());
        assert!(m.button_center(Target::Value, &s).is_some());
        let held = held_at(&ACTIVE_GAUGES, 2.0 * PITCH);
        assert_eq!((held.value_rect(&s), held.button_center(Target::Value, &s)), (Rect::EMPTY, None));
        let mut sliding = held;
        sliding.release(0);
        sliding.slide_to(0, 0);
        assert_eq!(sliding.value_rect(&s), Rect::EMPTY);
    }

    #[test]
    fn button_centers_are_where_taps_reach_their_targets() {
        let s = st(Coolant);
        for page in [&MAIN, &ACTIVE_GAUGES, &HOT_SWAP_GAUGES, &LONG] {
            let last = page.rows.len() - 1;
            // At rest on each option: the header, the value and every other
            // option between the limits, but never the one in the selector.
            for sel in 0..=last {
                let m = at(page, sel);
                for target in [Target::Header, Target::Value] {
                    let (x, y) = m.button_center(target, &s).unwrap_or_else(|| panic!("{page:?} on {sel}: no {target:?}"));
                    assert_eq!(m.hit_test(x, y), Some(target), "{page:?} on {sel}");
                }
                for i in 0..=last {
                    let shown = i != sel && (VIEW_TOP + 1.0..VIEW_BOTTOM - 1.0).contains(&m.row_y(i));
                    let center = m.button_center(Target::Row(i), &s);
                    assert_eq!(center.is_some(), shown, "{page:?} on {sel}: row {i} at {}", m.row_y(i));
                    if let Some((x, y)) = center {
                        assert_eq!(m.hit_test(x, y), Some(Target::Row(i)), "{page:?} on {sel}: row {i}");
                    }
                }
            }
            // Held between options, and sliding from the first to the last:
            // no value, and no row while it crosses the selector.
            let mut sliding = at(page, 0);
            sliding.slide_to(last, 0);
            sliding.tick(SLIDE_MS / 3, &st(Boost));
            for m in [held_at(page, last as f32 * PITCH / 2.0 + PITCH / 4.0), sliding] {
                assert_eq!(m.button_center(Target::Value, &s), None, "{page:?}");
                for i in 0..=last {
                    if let Some((x, y)) = m.button_center(Target::Row(i), &s) {
                        assert_eq!(m.hit_test(x, y), Some(Target::Row(i)), "{page:?}: row {i}");
                    } else if (VIEW_TOP + 1.0..VIEW_BOTTOM - 1.0).contains(&m.row_y(i)) {
                        assert!((m.row_y(i) - CY).abs() < PITCH / 2.0 + 1.0, "{page:?}: row {i} at {} has no center", m.row_y(i));
                    }
                }
            }
        }
    }

    #[test]
    fn taps_stop_at_the_limits() {
        // Moved so an option's middle is just above the top limit: just
        // below the limit it's that option, just above it's the header.
        let m = held_at(&LONG, CY + PITCH - (VIEW_TOP - 10.0));
        let x = crate::px_i(120.0);
        assert_eq!(m.hit_test(x, VIEW_TOP as i32 + 3), Some(Target::Row(1)));
        assert_eq!(m.hit_test(x, VIEW_TOP as i32 - 3), Some(Target::Header));
        // And it isn't drawn above the limit either.
        let s = st(Boost);
        let labels = m.changes(&m, &s, &s);
        assert!(labels.as_slice().iter().all(|r| r.y0 >= VIEW_TOP as i32 - 1), "{labels:?}");
    }
}
