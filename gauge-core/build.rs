//! Rasterizes the Science Gothic variable font into 4-bit alpha glyph atlases.
//!
//! Each `FontSpec` picks variation-axis values (weight/width), a target cap height
//! and the characters needed. Cap heights are given at the 480 px design size and
//! scaled to the panel. The output is `$OUT_DIR/fonts.rs`, which `src/font.rs`
//! includes, plus one `.a4` bitmap blob per font.
//!
//! It also fixes the panel size: `GAUGE_PANEL_SIZE` (`<width>x<height>`, 480x480
//! when unset) becomes `WIDTH` and `HEIGHT` in `$OUT_DIR/display_size.rs`, which
//! `src/display_size.rs` includes. Each firmware board sets it in its
//! `.cargo/config.toml`.

use std::{env, fmt::Write as _, fs, path::PathBuf};

use ab_glyph::{
    Font as _, FontRef, Glyph, OutlineCurve, OutlinedGlyph, Point, PxScale, Rect, ScaleFont as _, VariableFont as _,
    point,
};

// Its own `#![allow(dead_code)]` covers the items only the library uses.
#[path = "src/panel_size.rs"]
mod panel_size;

/// The panel size from `GAUGE_PANEL_SIZE`, or the default when it's unset.
/// Anything else is a build error: a typo must not quietly build for 480×480.
fn panel_size() -> (usize, usize) {
    println!("cargo:rerun-if-env-changed={}", panel_size::ENV_VAR);
    match env::var(panel_size::ENV_VAR) {
        Err(env::VarError::NotPresent) => panel_size::DEFAULT,
        Err(env::VarError::NotUnicode(raw)) => panic!(
            "{}={raw:?} is not a panel size (not valid Unicode); expected <width>x<height>, e.g. 466x466",
            panel_size::ENV_VAR
        ),
        Ok(raw) => panel_size::parse(&raw).unwrap_or_else(|why| {
            panic!(
                "{}=\"{raw}\" is not a panel size ({why}); expected <width>x<height>, e.g. 466x466",
                panel_size::ENV_VAR
            )
        }),
    }
}

struct FontSpec {
    /// Name of the generated `static`.
    name: &'static str,
    /// Height in pixels of `cap_ref` (digit or capital height) at the 480 px
    /// design size.
    cap_px: f32,
    cap_ref: char,
    wght: f32,
    wdth: f32,
    chars: &'static str,
    /// Give every digit the same advance (centered in its cell) so numbers don't
    /// shift sideways as they change.
    tabular_digits: bool,
}

const UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";

const SPECS: &[FontSpec] = &[
    FontSpec {
        name: "READOUT",
        cap_px: 64.0,
        cap_ref: '0',
        wght: 700.0,
        wdth: 76.0,
        chars: "0123456789-\u{2212}. ",
        tabular_digits: true,
    },
    FontSpec {
        name: "READOUT_SMALL",
        cap_px: 40.0,
        cap_ref: '0',
        wght: 700.0,
        wdth: 76.0,
        chars: "0123456789.",
        tabular_digits: true,
    },
    FontSpec {
        name: "TICK",
        cap_px: 14.0,
        cap_ref: '0',
        wght: 500.0,
        wdth: 100.0,
        chars: "", // UPPER + extras, filled in below
        tabular_digits: false,
    },
    FontSpec {
        name: "LABEL",
        cap_px: 17.0,
        cap_ref: 'H',
        wght: 600.0,
        wdth: 100.0,
        chars: "", // UPPER + extras, filled in below
        tabular_digits: false,
    },
    FontSpec {
        name: "GAUGE_NAME",
        cap_px: 21.0,
        cap_ref: 'H',
        wght: 600.0,
        wdth: 100.0,
        chars: "", // UPPER + extras, filled in below
        tabular_digits: false,
    },
    FontSpec {
        name: "MENU",
        cap_px: 20.0,
        cap_ref: 'H',
        wght: 600.0,
        wdth: 85.0,
        chars: "", // UPPER + extras, filled in below
        tabular_digits: false,
    },
];

fn chars_for(spec: &FontSpec) -> String {
    match spec.name {
        "TICK" => format!("{UPPER}0123456789-\u{2212} "),
        "LABEL" => format!("{UPPER}0123456789.:-/ \u{b0}"),
        "GAUGE_NAME" => format!("{UPPER}. "),
        "MENU" => format!("{UPPER}0123456789%+\u{2212}:- "),
        _ => spec.chars.to_string(),
    }
}

/// `glyph`'s outline, bounded by where its curves really reach.
///
/// ab_glyph sizes a glyph's bitmap from the bounds ttf-parser reports, and for
/// a varied glyph ttf-parser truncates them to whole font units towards zero:
/// an edge at -0.7 units is reported at 0, so the outline can reach a sliver
/// past the bitmap. The rasterizer keeps one running sum across the whole
/// bitmap, so the part of an edge it loses there leaks into every pixel after
/// it: MENU's X (wdth 85) came out as a grey square with the X inverted in it.
/// Each curve stays within its points, so their box holds the whole outline.
fn outline_glyph(font: &FontRef, glyph: Glyph) -> Option<OutlinedGlyph> {
    let mut outline = font.outline(glyph.id)?;
    let (mut lo, mut hi) = (point(f32::MAX, f32::MAX), point(f32::MIN, f32::MIN));
    let mut take = |p: &Point| {
        lo = point(lo.x.min(p.x), lo.y.min(p.y));
        hi = point(hi.x.max(p.x), hi.y.max(p.y));
    };
    for curve in &outline.curves {
        match curve {
            OutlineCurve::Line(a, b) => [a, b].into_iter().for_each(&mut take),
            OutlineCurve::Quad(a, b, c) => [a, b, c].into_iter().for_each(&mut take),
            OutlineCurve::Cubic(a, b, c, d) => [a, b, c, d].into_iter().for_each(&mut take),
        }
    }
    if outline.curves.is_empty() {
        return None;
    }
    // Font units, y up; ab_glyph keeps the top in `min` and the bottom in `max`.
    outline.bounds = Rect { min: point(lo.x, hi.y), max: point(hi.x, lo.y) };
    let scale_factor = font.as_scaled(glyph.scale).scale_factor();
    Some(OutlinedGlyph::new(glyph, outline, scale_factor))
}

/// 0..=1 coverage to a 4-bit level.
fn q4(c: f32) -> u8 {
    (c.clamp(0.0, 1.0) * 15.0 + 0.5) as u8
}

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let font_path = manifest.join("../assets/fonts/ScienceGothic-Variable.ttf");
    println!("cargo:rerun-if-changed={}", font_path.display());
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/panel_size.rs");

    let data = fs::read(&font_path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", font_path.display()));
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    let (width, height) = panel_size();
    fs::write(
        out_dir.join("display_size.rs"),
        format!("pub const WIDTH: usize = {width};\npub const HEIGHT: usize = {height};\n"),
    )
    .expect("write display_size.rs");
    let font_scale = panel_size::scale(width, height);

    let mut rs = String::from("// @generated by gauge-core/build.rs. Do not edit.\n\n");

    for spec in SPECS {
        let mut font = FontRef::try_from_slice(&data).expect("parse font");
        assert!(font.set_variation(b"wght", spec.wght), "no wght axis");
        assert!(font.set_variation(b"wdth", spec.wdth), "no wdth axis");

        // Scale so that the reference glyph is exactly the cap height tall.
        let cap_px = spec.cap_px * font_scale;
        let probe = font
            .outline_glyph(font.glyph_id(spec.cap_ref).with_scale(PxScale::from(100.0)))
            .expect("reference glyph");
        let probe_bounds = probe.px_bounds();
        let h100 = probe_bounds.height();
        let scale = PxScale::from(100.0 * cap_px / h100);
        let scaled = font.as_scaled(scale);

        let tab_advance = if spec.tabular_digits {
            ('0'..='9')
                .map(|c| scaled.h_advance(font.glyph_id(c)))
                .fold(0.0f32, f32::max)
        } else {
            0.0
        };

        let mut bitmap: Vec<u8> = Vec::new();
        let mut glyphs = String::new();
        for ch in chars_for(spec).chars() {
            let id = font.glyph_id(ch);
            assert!(id.0 != 0 || ch == ' ', "font has no glyph for {ch:?}");
            let natural = scaled.h_advance(id);
            let (advance, shift) = if spec.tabular_digits && ch.is_ascii_digit() {
                (tab_advance, (tab_advance - natural) / 2.0)
            } else {
                (natural, 0.0)
            };

            let glyph = id.with_scale_and_position(scale, point(shift, 0.0));
            let (w, h, left, top, offset) = match outline_glyph(&font, glyph) {
                Some(og) => {
                    let b = og.px_bounds();
                    let (w, h) = (b.width() as usize, b.height() as usize);
                    let mut cov = vec![0f32; w * h];
                    og.draw(|x, y, c| {
                        let (x, y) = (x as usize, y as usize);
                        if x < w && y < h {
                            cov[y * w + x] = c;
                        }
                    });
                    let offset = bitmap.len();
                    for y in 0..h {
                        for x in (0..w).step_by(2) {
                            let hi = q4(cov[y * w + x]);
                            let lo = if x + 1 < w { q4(cov[y * w + x + 1]) } else { 0 };
                            bitmap.push((hi << 4) | lo);
                        }
                    }
                    (w, h, b.min.x as i32, b.min.y as i32, offset)
                }
                None => (0, 0, 0, 0, bitmap.len()),
            };
            writeln!(
                glyphs,
                "        Glyph {{ ch: '\\u{{{:x}}}', w: {w}, h: {h}, left: {left}, top: {top}, advance: {}, offset: {offset} }},",
                ch as u32,
                advance.round() as i32,
            )
            .unwrap();
        }

        let blob = format!("{}.a4", spec.name.to_lowercase());
        fs::write(out_dir.join(&blob), &bitmap).unwrap();
        writeln!(
            rs,
            "pub static {name}: Font = Font {{\n    cap_height: {cap},\n    ascent: {asc},\n    descent: {desc},\n    data: include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{blob}\")),\n    glyphs: &[\n{glyphs}    ],\n}};\n",
            name = spec.name,
            cap = cap_px.round() as i32,
            asc = scaled.ascent().round() as i32,
            desc = scaled.descent().round() as i32,
        )
        .unwrap();
    }

    fs::write(out_dir.join("fonts.rs"), rs).unwrap();
}
