//! The gauge renderer.
//!
//! Static parts of a gauge (grey track, ticks, numbers, labels) are drawn once
//! into a *face* buffer when the gauge is selected. Each frame only the regions
//! whose dynamic content changed are recomposed: copy the face, cut the lit part
//! of the track to black, blend the lit blocks, then draw the readout and the
//! demo badge. Every region is rebuilt from scratch, so incremental updates
//! give exactly the same pixels as a full redraw.

use alloc::vec::Vec;

use crate::canvas::Canvas;
use crate::color::{self, Color};
use crate::dial::{self, CX, CY, rad};
use crate::font::{self, Align, Font};
use crate::gauges::{GaugeKind, GaugeSpec, Readout};
use crate::geom::{Rect, SCREEN};
use crate::raster::{self, Mask, coverage, polar};
use crate::{HEIGHT, WIDTH, px, px_i};

// Layout of the center area, relative to the dial center. From the top: the
// readout, the units, the gauge's name, then the demo badge (in demo mode).
// Lengths are given at the 480 px design size and scaled with `px`/`px_i`.
// `cargo run -p sim` prints the text widths these depend on, and the tests
// check that nothing collides with the tick numbers.
const C_X: i32 = CX as i32;
const C_Y: i32 = CY as i32;
/// Where a tick number at 12 o'clock would end: the lowest the top row of
/// numbers reaches.
const TOP_TICKS_BOTTOM: i32 = C_Y - dial::LABEL_R_MAX as i32 + font::TICK.cap_height;
/// The readout is centered on the dial's vertical axis, with its baseline set
/// so the digits leave as much space above them (to the top tick numbers) as
/// below (to the top of the units).
const READOUT_BASELINE: i32 = (TOP_TICKS_BOTTOM + UNITS_TOP + font::READOUT.cap_height) / 2;
const NAME_BASELINE: i32 = C_Y + px_i(190.0);
/// Units sit centered above the name, separated by this gap.
const UNITS_GAP: i32 = px_i(25.0);
const UNITS_BASELINE: i32 = NAME_BASELINE - font::GAUGE_NAME.cap_height - UNITS_GAP;
const UNITS_TOP: i32 = UNITS_BASELINE - font::LABEL.cap_height;
/// The demo badge, a gold disc with a "D" cut out of it, sits centered below
/// the name, separated from its baseline by this gap.
const BADGE_GAP: f32 = px(11.0);
const BADGE_R: f32 = px(15.0);
const BADGE_CY: f32 = NAME_BASELINE as f32 + BADGE_GAP + BADGE_R;

/// Everything dynamic on a gauge screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    /// Lit segments, as a half-open index range.
    pub lit: (usize, usize),
    pub readout: Readout,
    /// Show the demo badge.
    pub demo: bool,
}

impl View {
    pub fn new(spec: &GaugeSpec, segment_value: Option<f32>, readout_value: Option<f32>, demo: bool) -> Self {
        Self { lit: spec.lit(segment_value), readout: spec.format(readout_value), demo }
    }

    fn is_lit(&self, i: usize) -> bool {
        (self.lit.0..self.lit.1).contains(&i)
    }
}

pub struct Renderer {
    face: &'static mut [Color],
    face_kind: Option<GaugeKind>,
    /// Per segment: the slice of track it covers (to cut the track to black when lit).
    slices: Vec<Mask>,
    /// Per segment: the lit block.
    blocks: Vec<Mask>,
    /// What is currently on screen; `None` forces a full redraw.
    shown: Option<View>,
}

impl Renderer {
    /// `face` must hold `WIDTH * HEIGHT` pixels. On the device it lives in PSRAM.
    pub fn new(face: &'static mut [Color]) -> Self {
        assert!(face.len() >= WIDTH * HEIGHT);
        let mut slices = Vec::with_capacity(dial::SEGMENTS);
        let mut blocks = Vec::with_capacity(dial::SEGMENTS);
        for i in 0..dial::SEGMENTS {
            // Slices tile the track exactly. The two end slices reach past the
            // track ends so nothing of it shows when they are lit.
            let mut a0 = rad(dial::boundary_deg(i));
            let mut a1 = rad(dial::boundary_deg(i + 1));
            if i == 0 {
                a0 -= rad(2.0);
            }
            if i == dial::SEGMENTS - 1 {
                a1 += rad(2.0);
            }
            let (r_in, r_out) = (dial::TRACK_R_IN - 1.5, dial::TRACK_R_OUT + 1.5);
            let rect = sector_bounds(r_in, r_out, a0, a1);
            slices.push(Mask::from_sdf(rect, |x, y| {
                let (rho, th) = polar(x, y, CX, CY);
                raster::sdf_annular_sector(rho, th, r_in, r_out, a0, a1)
            }));

            let mid = rad(dial::boundary_deg(i) + dial::SEG_DEG / 2.0);
            let half = rad(dial::BLOCK_DEG / 2.0);
            let r_mid = 0.5 * (dial::BLOCK_R_IN + dial::BLOCK_R_OUT);
            let half_h = 0.5 * (dial::BLOCK_R_OUT - dial::BLOCK_R_IN);
            let rect = sector_bounds(dial::BLOCK_R_IN - 1.0, dial::BLOCK_R_OUT + 1.0, mid - half, mid + half);
            blocks.push(Mask::from_sdf(rect, |x, y| {
                let (rho, th) = polar(x, y, CX, CY);
                raster::sdf_block(rho, th, r_mid, half_h, mid, half, dial::BLOCK_CORNER)
            }));
        }
        Self { face, face_kind: None, slices, blocks, shown: None }
    }

    /// Renders the static face for `spec` unless it is already the current one.
    pub fn prepare(&mut self, spec: &GaugeSpec) {
        if self.face_kind != Some(spec.kind) {
            draw_face(&mut Canvas::new(self.face, WIDTH, HEIGHT), spec);
            self.face_kind = Some(spec.kind);
            self.shown = None;
        }
    }

    /// Forgets what is on screen (e.g. after the menu drew over it).
    pub fn invalidate(&mut self) {
        self.shown = None;
    }

    /// Brings the screen up to date with `view` and returns the changed area.
    pub fn draw(&mut self, cv: &mut Canvas, spec: &GaugeSpec, view: View) -> Rect {
        self.prepare(spec);
        let dirty = match &self.shown {
            None => {
                self.compose(cv, spec, &view, SCREEN);
                SCREEN
            }
            Some(old) => {
                let mut dirty = Rect::EMPTY;
                for i in 0..dial::SEGMENTS {
                    if old.is_lit(i) != view.is_lit(i) {
                        let r = self.slices[i].rect.union(&self.blocks[i].rect);
                        self.compose(cv, spec, &view, r);
                        dirty = dirty.union(&r);
                    }
                }
                if old.readout != view.readout {
                    let r = readout_rect(&old.readout).union(&readout_rect(&view.readout));
                    self.compose(cv, spec, &view, r);
                    dirty = dirty.union(&r);
                }
                if old.demo != view.demo {
                    let r = badge_rect();
                    self.compose(cv, spec, &view, r);
                    dirty = dirty.union(&r);
                }
                dirty
            }
        };
        self.shown = Some(view);
        dirty
    }

    /// Rebuilds `clip` from the face plus the dynamic content of `view`.
    fn compose(&self, cv: &mut Canvas, spec: &GaugeSpec, view: &View, clip: Rect) {
        let clip = clip.intersect(&cv.bounds());
        if clip.is_empty() {
            return;
        }
        cv.copy_rect_from(self.face, clip);

        // Cut the lit stretch out of the grey track. Adjacent slice coverages
        // sum to exactly 1 on shared edges, so summing them per pixel gives a
        // seamless cut-out for the whole contiguous lit run.
        let lit = view.lit.0..view.lit.1;
        let mut cut_area = Rect::EMPTY;
        for i in lit.clone() {
            cut_area = cut_area.union(&self.slices[i].rect.intersect(&clip));
        }
        if !cut_area.is_empty() {
            let candidates: Vec<&Mask> =
                lit.clone().map(|i| &self.slices[i]).filter(|m| m.rect.intersects(&cut_area)).collect();
            cv.shade(cut_area, clip, |x, y| {
                let (px, py) = (x as i32, y as i32);
                let sum: u32 = candidates.iter().map(|m| m.at(px, py) as u32).sum();
                (sum > 0).then_some((color::BLACK, sum.min(255) as u8))
            });
        }

        for i in lit {
            let m = &self.blocks[i];
            if m.rect.intersects(&clip) {
                cv.blend_mask(m.rect, &m.data, spec.segment_color(i), clip);
            }
        }

        if readout_rect(&view.readout).intersects(&clip) {
            draw_readout(cv, &view.readout, clip);
        }
        if view.demo && badge_rect().intersects(&clip) {
            draw_badge(cv, clip);
        }
    }
}

/// Bounding box of an annular sector, padded by two pixels.
fn sector_bounds(r_in: f32, r_out: f32, a0: f32, a1: f32) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    const STEPS: usize = 16;
    for k in 0..=STEPS {
        let a = a0 + (a1 - a0) * k as f32 / STEPS as f32;
        for r in [r_in, r_out] {
            let (x, y) = (CX + r * libm::sinf(a), CY - r * libm::cosf(a));
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    Rect::bounding(x0, y0, x1, y1).expand(2)
}

/// One run of readout text.
struct Piece {
    font: &'static Font,
    text_minor: bool,
    x: i32,
    align: Align,
}

/// The readout is centered as a whole: for "−12.4" the large "−12" and the
/// small ".4" together. Centering uses advance widths rather than ink, so a
/// number keeps its place while its digits change (digits are tabular).
fn readout_pieces(r: &Readout) -> [Option<Piece>; 2] {
    match &r.minor {
        None => [Some(Piece { font: &font::READOUT, text_minor: false, x: C_X, align: Align::Center }), None],
        Some(minor) => {
            let major_w = font::READOUT.width(&r.major);
            let total = major_w + font::READOUT_SMALL.width(minor);
            let split = C_X - total / 2 + major_w;
            [
                Some(Piece { font: &font::READOUT, text_minor: false, x: split, align: Align::Right }),
                Some(Piece { font: &font::READOUT_SMALL, text_minor: true, x: split, align: Align::Left }),
            ]
        }
    }
}

fn piece_text<'a>(p: &Piece, r: &'a Readout) -> &'a str {
    if p.text_minor { r.minor.as_deref().unwrap_or("") } else { &r.major }
}

fn readout_rect(r: &Readout) -> Rect {
    readout_pieces(r)
        .iter()
        .flatten()
        .map(|p| p.font.ink_rect(piece_text(p, r), p.x, READOUT_BASELINE, p.align))
        .fold(Rect::EMPTY, |a, b| a.union(&b))
}

fn draw_readout(cv: &mut Canvas, r: &Readout, clip: Rect) {
    for p in readout_pieces(r).iter().flatten() {
        p.font.draw(cv, piece_text(p, r), p.x, READOUT_BASELINE, p.align, color::WHITE, clip);
    }
}

fn badge_rect() -> Rect {
    Rect::bounding(CX - BADGE_R, BADGE_CY - BADGE_R, CX + BADGE_R, BADGE_CY + BADGE_R).expand(1)
}

fn draw_badge(cv: &mut Canvas, clip: Rect) {
    cv.shade(badge_rect(), clip, |x, y| {
        let (dx, dy) = (x - CX, y - BADGE_CY);
        Some((color::GOLD, coverage(libm::sqrtf(dx * dx + dy * dy) - BADGE_R)))
    });
    // Center the letter's ink rather than its advance, which has more room on
    // one side than the other.
    let ink = font::LABEL.ink_rect("D", 0, 0, Align::Left);
    let x = libm::roundf(CX - (ink.x0 + ink.x1) as f32 / 2.0) as i32;
    let baseline = libm::roundf(BADGE_CY - (ink.y0 + ink.y1) as f32 / 2.0) as i32;
    font::LABEL.draw(cv, "D", x, baseline, Align::Left, color::BLACK, clip);
}

/// Where a tick number goes: its center x and baseline. The number's box is
/// pushed as far out as it can go without crossing `LABEL_R_MAX`, so all
/// numbers sit the same distance from the ticks.
fn tick_label_pos(label: &str, angle: f32) -> (i32, i32) {
    let f = &font::TICK;
    let (s, c) = (libm::sinf(angle), libm::cosf(angle));
    let half_w = f.width(label) as f32 / 2.0;
    let half_h = f.cap_height as f32 / 2.0;
    let d = dial::LABEL_R_MAX - (libm::fabsf(half_w * s) + libm::fabsf(half_h * c));
    let (tx, ty) = (CX + d * s, CY - d * c);
    (libm::roundf(tx) as i32, libm::roundf(ty + half_h) as i32)
}

/// Draws the static face of a gauge.
pub fn draw_face(cv: &mut Canvas, spec: &GaugeSpec) {
    cv.fill_rect(SCREEN, color::BLACK);

    // Grey track along the whole sweep.
    let (a0, a1) = (rad(dial::SWEEP_START_DEG), rad(dial::SWEEP_END_DEG));
    let ring = Rect::bounding(
        CX - dial::TRACK_R_OUT - 2.0,
        CY - dial::TRACK_R_OUT - 2.0,
        CX + dial::TRACK_R_OUT + 2.0,
        CY + dial::TRACK_R_OUT + 2.0,
    );
    let (r_lo, r_hi) = (dial::TRACK_R_IN - 1.0, dial::TRACK_R_OUT + 1.0);
    let (r_lo2, r_hi2) = (r_lo * r_lo, r_hi * r_hi);
    cv.shade(ring, SCREEN, |x, y| {
        let (dx, dy) = (x - CX, y - CY);
        let d2 = dx * dx + dy * dy;
        if d2 < r_lo2 || d2 > r_hi2 {
            return None;
        }
        let (rho, th) = polar(x, y, CX, CY);
        Some((color::TRACK_GREY, coverage(raster::sdf_annular_sector(rho, th, dial::TRACK_R_IN, dial::TRACK_R_OUT, a0, a1))))
    });

    // Ticks and their numbers.
    for t in spec.ticks {
        let angle = rad(spec.scale.angle(t.value));
        let (len, half_w) = if t.label.is_some() {
            (dial::MAJOR_TICK_LEN, dial::MAJOR_TICK_HALF_W)
        } else {
            (dial::MINOR_TICK_LEN, dial::MINOR_TICK_HALF_W)
        };
        let (r0, r1) = (dial::TICK_R_OUT - len, dial::TICK_R_OUT);
        let (s, c) = (libm::sinf(angle), libm::cosf(angle));
        let bounds = Rect::bounding(
            CX + (r0 * s).min(r1 * s),
            CY - (r0 * c).max(r1 * c),
            CX + (r0 * s).max(r1 * s),
            CY - (r0 * c).min(r1 * c),
        )
        .expand(libm::ceilf(half_w) as i32 + 2);
        cv.shade(bounds, SCREEN, |x, y| {
            Some((color::TICK_WHITE, coverage(raster::sdf_radial_bar(x, y, CX, CY, angle, r0, r1, half_w))))
        });

        if let Some(label) = t.label {
            let (x, baseline) = tick_label_pos(label, angle);
            font::TICK.draw(cv, label, x, baseline, Align::Center, color::TICK_WHITE, SCREEN);
        }
    }

    // Units above the gauge's name.
    font::LABEL.draw(cv, spec.units, C_X, UNITS_BASELINE, Align::Center, color::WHITE, SCREEN);
    font::GAUGE_NAME.draw(cv, spec.bottom_label, C_X, NAME_BASELINE, Align::Center, color::WHITE, SCREEN);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gauges::GaugeKind;
    use alloc::boxed::Box;
    use alloc::vec;

    fn leak_buf() -> &'static mut [Color] {
        Box::leak(vec![0u16; WIDTH * HEIGHT].into_boxed_slice())
    }

    /// Incremental updates must leave exactly the pixels a full redraw would.
    #[test]
    fn incremental_matches_full_redraw() {
        let mut inc = Renderer::new(leak_buf());
        let mut full = Renderer::new(leak_buf());
        let mut fb_inc = vec![0u16; WIDTH * HEIGHT];
        let mut fb_full = vec![0u16; WIDTH * HEIGHT];

        for spec in GaugeKind::ALL.map(GaugeKind::spec) {
            let (lo, hi) = (spec.min() - 5.0, spec.max() + 5.0);
            let steps = 60;
            for k in 0..=steps * 2 {
                // Up and back down, plus a few dropouts and demo toggles.
                let t = if k <= steps { k } else { 2 * steps - k } as f32 / steps as f32;
                let v = (k % 17 != 5).then_some(lo + (hi - lo) * t);
                let view = View::new(spec, v, v, k % 23 < 11);
                inc.draw(&mut Canvas::new(&mut fb_inc, WIDTH, HEIGHT), spec, view.clone());
                full.invalidate();
                full.draw(&mut Canvas::new(&mut fb_full, WIDTH, HEIGHT), spec, view);
                if k % 7 == 0 || k == steps * 2 {
                    let diff = fb_inc.iter().zip(&fb_full).filter(|(a, b)| a != b).count();
                    assert_eq!(diff, 0, "{:?} step {k}: {diff} pixels differ", spec.kind);
                }
            }
        }
    }

    /// Glyph ink boxes of everything in the center of `spec`'s face that must
    /// not touch: each tick number, the readout at `values`, the badge, the
    /// units and the name. Glyph by glyph, because a whole string's box is
    /// misleading: the minus sign of "−15.0" sits at mid-height.
    fn center_items(spec: &GaugeSpec, values: impl Iterator<Item = Option<f32>>) -> Vec<(String, Vec<Rect>)> {
        let solid = |v: Vec<Rect>| v.into_iter().filter(|r| !r.is_empty()).collect::<Vec<_>>();
        let mut items = Vec::new();
        for t in spec.ticks {
            if let Some(label) = t.label {
                let (x, baseline) = tick_label_pos(label, rad(spec.scale.angle(t.value)));
                items.push((format!("tick {label}"), solid(font::TICK.glyph_rects(label, x, baseline, Align::Center).collect())));
            }
        }
        items.push(("units".into(), solid(font::LABEL.glyph_rects(spec.units, C_X, UNITS_BASELINE, Align::Center).collect())));
        items.push((
            "name".into(),
            solid(font::GAUGE_NAME.glyph_rects(spec.bottom_label, C_X, NAME_BASELINE, Align::Center).collect()),
        ));
        items.push(("badge".into(), vec![badge_rect()]));
        for v in values {
            let r = spec.format(v);
            let glyphs = readout_pieces(&r)
                .iter()
                .flatten()
                .flat_map(|p| p.font.glyph_rects(piece_text(p, &r), p.x, READOUT_BASELINE, p.align).collect::<Vec<_>>())
                .collect();
            items.push((format!("readout {:?}{}", r.major, r.minor.as_deref().unwrap_or("")), solid(glyphs)));
        }
        items
    }

    /// Distance in pixels between two boxes (0 if they overlap).
    fn gap(a: &Rect, b: &Rect) -> f32 {
        let dx = (b.x0 - a.x1).max(a.x0 - b.x1).max(0) as f32;
        let dy = (b.y0 - a.y1).max(a.y0 - b.y1).max(0) as f32;
        libm::sqrtf(dx * dx + dy * dy)
    }

    /// Readings `kind` can show beyond its scale. Coolant, intake air and
    /// boost come straight off the CAN bus, so their readouts show whatever
    /// the decoders yield: for the temperatures, every whole degree (the
    /// integer readout) from −40 °F on a cold start to far past the top; for
    /// boost, every 0.1 psi from the lowest MAP under the highest valid
    /// barometric pressure to the highest MAP over the lowest.
    fn off_scale_readings(kind: GaugeKind) -> Vec<Option<f32>> {
        use crate::can;
        match kind {
            GaugeKind::Coolant => {
                let decode = |raw| can::decode_coolant_f(can::COOLANT_ID, &[raw]).unwrap();
                let (lo, hi) = (decode(0), decode(can::COOLANT_INVALID - 1));
                (libm::floorf(lo) as i32..=libm::ceilf(hi) as i32).map(|f| Some(f as f32)).collect()
            }
            GaugeKind::Boost => {
                let map = |raw| can::decode_map_kpa(can::MAP_ID, &[0, 0, 0, 0, 0, 0, raw]).unwrap();
                let lo = can::boost_psi(map(0), *can::BARO_VALID_KPA.end());
                let hi = can::boost_psi(map(can::MAP_INVALID - 1), *can::BARO_VALID_KPA.start());
                (libm::floorf(lo * 10.0) as i32..=libm::ceilf(hi * 10.0) as i32).map(|t| Some(t as f32 / 10.0)).collect()
            }
            GaugeKind::IntakeTemp => {
                let decode = |raw| can::decode_intake_f(can::INTAKE_ID, &[0, 0, 0, 0, raw]).unwrap();
                let (lo, hi) = (decode(0), decode(can::INTAKE_INVALID - 1));
                (libm::floorf(lo) as i32..=libm::ceilf(hi) as i32).map(|f| Some(f as f32)).collect()
            }
            GaugeKind::OilTemp | GaugeKind::Tach => Vec::new(),
        }
    }

    /// The readout (at every value), badge, units and name must keep clear of
    /// the tick numbers and of each other.
    #[test]
    fn center_layout_clears_tick_numbers() {
        const MIN_GAP: f32 = px(8.0);
        for spec in GaugeKind::ALL.map(GaugeKind::spec) {
            // Every 0.1 unit (every 10 for the tachometer), a little past both ends.
            let step = if spec.max() - spec.min() > 1000.0 { 10.0 } else { 0.1 };
            let steps = ((spec.max() - spec.min()) / step) as usize + 20;
            let sweep = (0..=steps).map(|i| Some(spec.min() - 10.0 * step + i as f32 * step));
            let values = sweep.chain(off_scale_readings(spec.kind)).chain([None]);
            let items = center_items(spec, values);
            let mut closest = f32::MAX;
            for (i, (a, ga)) in items.iter().enumerate() {
                for (b, gb) in &items[i + 1..] {
                    // Readouts at different values never share the screen, nor do tick numbers matter to each other.
                    let both = |p: &str| a.starts_with(p) && b.starts_with(p);
                    if both("readout") || both("tick") {
                        continue;
                    }
                    for ra in ga {
                        for rb in gb {
                            let d = gap(ra, rb);
                            closest = closest.min(d);
                            assert!(d >= MIN_GAP, "{:?}: {a} {ra:?} is {d:.1} px from {b} {rb:?}", spec.kind);
                        }
                    }
                }
            }
            std::println!("{:?}: closest gap {closest:.1} px", spec.kind);
        }
    }

    /// The badge sits low on the screen, close to the round panel's edge and
    /// between the ends of the track. It must stay on screen wherever the
    /// pixel shift moves it, and keep clear of every segment's slice of track
    /// and lit block.
    #[test]
    fn badge_stays_on_screen_and_clear_of_segments() {
        const MIN_GAP: f32 = px(8.0);
        // The panel shows only the circle inscribed in it, and the pixel shift
        // can move the badge anywhere within this box. Both are convex, so the
        // box is inside the circle if its corners are.
        let reach = badge_rect().expand(crate::pixel_shift::MAX_OFFSET);
        let visible_r = CX.min(CY);
        let mut edge_room = f32::MAX;
        for (x, y) in [(reach.x0, reach.y0), (reach.x1, reach.y0), (reach.x0, reach.y1), (reach.x1, reach.y1)] {
            let (dx, dy) = (x as f32 - CX, y as f32 - CY);
            let room = visible_r - libm::sqrtf(dx * dx + dy * dy);
            edge_room = edge_room.min(room);
            assert!(room >= 0.0, "shifted badge {reach:?} reaches {:.1} px past the panel's edge at ({x},{y})", -room);
        }

        let r = Renderer::new(leak_buf());
        let mut closest = f32::MAX;
        for (what, masks) in [("slice", &r.slices), ("block", &r.blocks)] {
            for (i, m) in masks.iter().enumerate() {
                let w = m.rect.width();
                for (k, _) in m.data.iter().enumerate().filter(|&(_, &c)| c > 0) {
                    let p = Rect::from_xywh(m.rect.x0 + k as i32 % w, m.rect.y0 + k as i32 / w, 1, 1);
                    let d = gap(&badge_rect(), &p);
                    closest = closest.min(d);
                    assert!(d >= MIN_GAP, "badge {:?} is {d:.1} px from {what} {i} at {p:?}", badge_rect());
                }
            }
        }
        std::println!("badge: {edge_room:.1} px from the panel's edge at full shift, {closest:.1} px from the nearest segment");
    }

    #[test]
    fn lit_track_is_fully_hidden() {
        // With every segment lit, no grey track pixel may survive anywhere in
        // the track's ring, including the gap at the bottom. Only the gauge's
        // name, which is white and reaches into the ring, is skipped.
        let mut r = Renderer::new(leak_buf());
        let mut fb = vec![0u16; WIDTH * HEIGHT];
        for spec in GaugeKind::ALL.map(GaugeKind::spec) {
            let full = spec.max() + 1.0;
            // Boost grows from 0 psi, so its vacuum side is never lit at full boost.
            if spec.lit(Some(full)) != (0, dial::SEGMENTS) {
                continue;
            }
            r.draw(&mut Canvas::new(&mut fb, WIDTH, HEIGHT), spec, View::new(spec, Some(full), Some(full), false));
            let name: Vec<Rect> = font::GAUGE_NAME
                .glyph_rects(spec.bottom_label, C_X, NAME_BASELINE, Align::Center)
                .map(|g| g.expand(1))
                .collect();
            for (i, &p) in fb.iter().enumerate() {
                let (px_x, px_y) = ((i % WIDTH) as i32, (i / WIDTH) as i32);
                if name.iter().any(|g| g.contains(px_x, px_y)) {
                    continue;
                }
                let (x, y) = (px_x as f32 + 0.5, px_y as f32 + 0.5);
                let (rho, _) = polar(x, y, CX, CY);
                if rho > dial::TRACK_R_IN - 1.0 && rho < dial::TRACK_R_OUT + 1.0 {
                    let (r8, g8, b8) = color::to_rgb888(p);
                    // Leftover track would show as r≈g≈b with all three lit. Every
                    // segment color has at least one channel near zero.
                    let greyish = r8.abs_diff(g8) < 24 && g8.abs_diff(b8) < 24 && r8.min(g8).min(b8) > 12;
                    assert!(!greyish, "{:?}: grey left at ({x},{y}): {p:04x}", spec.kind);
                }
            }
        }
    }
}
