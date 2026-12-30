//! Desktop simulator: renders gauge screens with the same code the firmware
//! runs and writes them to `sim/out/<width>x<height>/` as PNGs, plus a contact
//! sheet of all of them and `screens.png`, the README's picture. Pixels outside
//! the round panel are shaded so the visible area is clear.
//!
//! `cargo run -p sim` renders the standard scenarios.
//! `cargo run -p sim -- sweep` also writes every frame of a 30 s demo sweep.

use std::{
    fs::File,
    io::BufWriter,
    path::{Path, PathBuf},
};

use gauge_core::{
    HEIGHT, WIDTH,
    app::{App, DOUBLE_TAP_MS, Readings},
    brightness::{Brightness, Level, Profile},
    canvas::Canvas,
    color::{self, Color},
    gauges::{BOOST, COOLANT, GaugeKind, GaugeSpec, INTAKE_TEMP, MIXTURE, OIL_TEMP, TACH},
    menu::{
        SLIDE_MS, Target, VALUE_HOLD_MS,
        slider::{Part, Slider},
    },
    render::{Renderer, View},
    saved::Saved,
    shift::{DOTS, ShiftLight},
};

/// One folder per panel size, so screens for different panels sit side by
/// side (`GAUGE_PANEL_SIZE` picks the size gauge-core is built for).
fn out_dir() -> PathBuf {
    PathBuf::from(format!("sim/out/{WIDTH}x{HEIGHT}"))
}

/// The display the menu is shown on: like the 1.75", one that can burn in.
const DISPLAY: Profile = Profile { default: Brightness::from_pct(60).unwrap(), default_dimmed: Brightness::from_pct(30).unwrap(), min_panel_pct: 5, burns_in: true };

fn main() {
    let out = out_dir();
    std::fs::create_dir_all(&out).expect("create output dir");
    let mut renderer = Renderer::new(leak_pixels(), leak_pixels());
    let mut fb = vec![0u16; WIDTH * HEIGHT];
    let mut shots: Vec<(String, Vec<u16>)> = Vec::new();

    // Each: the gauge, the file name, the value, the demo badge, the
    // shift dots, if they show, and the lean warning. TACH ONLY (the default)
    // shows the dots on every tach screen; ALL GAUGES on the others with
    // "dots" in their name.
    type Shot = (&'static GaugeSpec, &'static str, Option<f32>, bool, Option<[Color; DOTS]>, bool);
    let gauge_shots: [Shot; 38] = [
        (&OIL_TEMP, "oil_120", Some(120.0), false, None, false),
        (&OIL_TEMP, "oil_167", Some(167.0), false, None, false),
        (&OIL_TEMP, "oil_265", Some(265.0), false, None, false),
        (&OIL_TEMP, "oil_300", Some(300.0), false, None, false),
        (&OIL_TEMP, "oil_fault", None, false, None, false),
        (&BOOST, "boost_-15", Some(-15.0), false, None, false),
        (&BOOST, "boost_-5.2", Some(-5.2), false, None, false),
        (&BOOST, "boost_0", Some(0.0), false, None, false),
        (&BOOST, "boost_4.5", Some(4.5), false, None, false),
        (&BOOST, "boost_4.5_dots", Some(4.5), false, Some(dots(Some(6450.0))), false),
        (&BOOST, "boost_10", Some(10.0), false, None, false),
        (&BOOST, "boost_demo", Some(-12.4), true, None, false),
        (&TACH, "tach_850", Some(850.0), false, Some(dots(Some(850.0))), false),
        (&TACH, "tach_4200", Some(4200.0), false, Some(dots(Some(4200.0))), false),
        (&TACH, "tach_5600", Some(5600.0), false, Some(dots(Some(5600.0))), false),
        (&TACH, "tach_6450", Some(6450.0), false, Some(dots(Some(6450.0))), false),
        (&TACH, "tach_7000", Some(7000.0), false, Some(dots(Some(7000.0))), false),
        (&TACH, "tach_7300", Some(7300.0), false, Some(dots(Some(7300.0))), false),
        (&TACH, "tach_fault", None, false, Some(dots(None)), false),
        (&COOLANT, "coolant_95", Some(95.0), false, None, false),
        (&COOLANT, "coolant_197", Some(197.0), false, None, false),
        (&COOLANT, "coolant_197_dots", Some(197.0), false, Some(dots(Some(5000.0))), false),
        (&COOLANT, "coolant_228", Some(228.0), false, None, false),
        (&COOLANT, "coolant_246", Some(246.0), false, None, false),
        (&INTAKE_TEMP, "intake_45", Some(45.0), false, None, false),
        (&INTAKE_TEMP, "intake_97", Some(97.0), false, None, false),
        (&INTAKE_TEMP, "intake_97_dots", Some(97.0), false, Some(dots(Some(5900.0))), false),
        (&INTAKE_TEMP, "intake_141", Some(141.0), false, None, false),
        (&INTAKE_TEMP, "intake_156", Some(156.0), false, None, false),
        (&INTAKE_TEMP, "intake_fault", None, false, None, false),
        (&MIXTURE, "mixture_10.5", Some(10.5), false, None, false),
        (&MIXTURE, "mixture_12.4", Some(12.4), false, None, false),
        (&MIXTURE, "mixture_14.7", Some(14.7), false, None, false),
        (&MIXTURE, "mixture_17.2", Some(17.2), false, None, false),
        (&MIXTURE, "mixture_29.4", Some(29.4), false, None, false),
        (&MIXTURE, "mixture_fault", None, false, None, false),
        (&MIXTURE, "mixture_12.8_warning", Some(12.8), false, None, true),
        (&MIXTURE, "mixture_demo_warning", Some(20.0), true, None, true),
    ];
    for (spec, name, value, demo, dots, warning) in gauge_shots {
        renderer.invalidate();
        let mut cv = Canvas::new(&mut fb, WIDTH, HEIGHT);
        renderer.draw(&mut cv, spec, View::new(spec, value, value, demo).with_dots(dots).with_warning(warning));
        shots.push((name.to_string(), fb.clone()));
    }

    // The menu, driven through the real app state machine: the main page as
    // it opens (ACTIVE in the selector), the active gauge page, a slide caught
    // partway, BOOST in the selector, then SELECT (the main page over the new
    // gauge). Then HOT SWAP and its page, COOLANT TEMP in the selector and
    // selected (back on the main page, where COOLANT TEMP is too long to fit
    // beside BRIGHTNESS's longer selector: it fades at its end, then scrolls
    // to show it), BRIGHTNESS, AUTO DIM, SHIFT SHOW stepped through OFF and ALL
    // GAUGES back to TACH ONLY, and DEMO off and on.
    let rd = Readings { oil_temp_f: Some(212.0), map_kpa: Some(34.0), baro_kpa: Some(101.6), rpm: Some(3000.0), coolant_f: Some(197.0), intake_f: Some(97.0), afr: Some(14.7), headlights: Some(false) };
    let mut app = App::new(Saved::default(), DISPLAY, leak_pixels());
    renderer.invalidate();
    app.frame(0, &rd, &mut renderer, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
    app.long_press(10);
    use Target::{Header, Row, Value};
    // Each step: its taps, then a frame `wait` ms later, kept if it's named.
    let steps: &[(Option<&str>, &[Target], u64)] = &[
        (Some("menu"), &[], 10),
        (Some("menu_active"), &[Value], 10),
        (Some("menu_active_sliding"), &[Row(0)], SLIDE_MS / 5),
        (Some("menu_active_boost"), &[], SLIDE_MS),
        (Some("menu_selected"), &[Value], 10),
        (Some("menu_hot_swap"), &[Row(1)], SLIDE_MS),
        (Some("menu_hot_swap_gauges"), &[Value], 10),
        (None, &[Row(2)], SLIDE_MS),
        (Some("menu_hot_swap_coolant"), &[Row(3)], SLIDE_MS),
        (Some("menu_hot_swap_chosen"), &[Value], 10),
        (Some("menu_hot_swap_chosen_scrolled"), &[], VALUE_HOLD_MS + 2_000),
        (Some("menu_brightness"), &[Row(2)], SLIDE_MS),
        (Some("menu_auto_dim"), &[Row(3)], SLIDE_MS),
        (Some("menu_shift_show"), &[Row(4)], SLIDE_MS),
        (Some("menu_shift_show_off"), &[Value], 10),
        (Some("menu_shift_show_all"), &[Value], 10),
        (None, &[Value], 10),
        (Some("menu_demo"), &[Row(5)], SLIDE_MS),
        (Some("menu_demo_on"), &[Value], 10),
        // DEMO off again, and back to BRIGHTNESS and into its page.
        (None, &[Value], 10),
        (None, &[Row(3)], SLIDE_MS),
        (None, &[Row(2)], SLIDE_MS),
        (None, &[Value], 10),
    ];
    let mut t = 20;
    for &(name, taps, wait) in steps {
        for &target in taps {
            let (x, y) = app.menu_button(target).unwrap_or_else(|| panic!("{target:?} not on screen"));
            app.tap(x, y, t);
        }
        t += wait;
        app.frame(t, &rd, &mut renderer, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        if let Some(name) = name {
            shots.push((name.to_string(), fb.clone()));
        }
        t += 10;
    }
    // The BRIGHTNESS page: as it opens, dragged to other levels, and with a
    // finger on + for the last percent, then SAVE, on the main page with the
    // new level.
    let at = |pct| Slider::bar_at(Brightness::from_pct(pct).unwrap());
    for (pct, (x, y)) in [(60, at(60)), (0, at(0)), (25, at(25)), (50, at(50)), (100, at(100)), (90, at(90)), (75, at(75)), (76, Part::More.center())] {
        app.press(x, y, t);
        assert_eq!(app.trying(Level::Standard).map(Brightness::pct), Some(pct));
        t += 10;
        app.frame(t, &rd, &mut renderer, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        shots.push((format!("brightness_{pct}"), fb.clone()));
        app.release(t);
    }
    let (x, y) = Part::Save.center();
    app.tap(x, y, t);
    t += 10;
    app.frame(t, &rd, &mut renderer, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
    shots.push(("menu_brightness_changed".to_string(), fb.clone()));
    // The AUTO DIM page, whose track ends at that level, 76%: as it opens, lower
    // and dragged as far as it goes. Then BACK.
    for (target, wait) in [(Row(3), SLIDE_MS), (Value, 10)] {
        let (x, y) = app.menu_button(target).unwrap_or_else(|| panic!("{target:?} not on screen"));
        app.tap(x, y, t);
        t += wait;
        app.frame(t, &rd, &mut renderer, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
    }
    for (pct, (x, y)) in [(30, at(30)), (10, at(10)), (76, at(100))] {
        app.press(x, y, t);
        assert_eq!(app.trying(Level::Dimmed).map(Brightness::pct), Some(pct));
        t += 10;
        app.frame(t, &rd, &mut renderer, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
        shots.push((format!("auto_dim_{pct}"), fb.clone()));
        app.release(t);
    }
    let (x, y) = Part::Header.center();
    app.tap(x, y, t);
    let (x, y) = app.menu_button(Header).expect("EXIT");
    app.tap(x, y, t);
    assert!(!app.menu_open(), "EXIT closed the menu");
    t += 10;
    // Then a double tap on the gauge: the hot swap gauge.
    let (cx, cy) = (WIDTH as i32 / 2, HEIGHT as i32 / 2);
    app.tap(cx, cy, t);
    app.tap(cx, cy, t + DOUBLE_TAP_MS);
    assert_eq!(app.gauge(), GaugeKind::Coolant, "the double tap swapped gauges");
    app.frame(t + 10 + DOUBLE_TAP_MS, &rd, &mut renderer, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
    shots.push(("hot_swap_coolant".to_string(), fb.clone()));

    print_metrics();

    for (name, px) in &shots {
        write_png(&out.join(format!("{name}.png")), px, WIDTH, HEIGHT, true);
    }
    write_sheet("contact_sheet.png", &shots.iter().collect::<Vec<_>>(), 4, false);
    let readme: Vec<_> =
        README_SHOTS.iter().map(|&n| shots.iter().find(|(name, _)| name == n).unwrap_or_else(|| panic!("no screen {n}"))).collect();
    write_sheet("screens.png", &readme, 3, true);
    println!("wrote {} screens to {}/, and screens.png for the README", shots.len(), out.display());

    if std::env::args().any(|a| a == "sweep") {
        sweep(&mut renderer, &mut fb);
    }
}

/// The shift dots at `rpm`, on the flash's "on" half.
fn dots(rpm: Option<f32>) -> [Color; DOTS] {
    let mut light = ShiftLight::default();
    light.update(rpm, 0);
    light.dots(0)
}

/// The README's picture (`docs/screens.png`), three to a row: each gauge near
/// the top of its scale (the mixture's single marker at 14.7, cruising), then
/// the menu's main and hot swap pages, and its BRIGHTNESS page.
const README_SHOTS: [&str; 9] = [
    "oil_300",
    "coolant_246",
    "intake_156",
    "boost_10",
    "tach_7000",
    "mixture_14.7",
    "menu",
    "menu_hot_swap_coolant",
    "brightness_75",
];

/// A full-screen pixel buffer that lives for the rest of the program.
fn leak_pixels() -> &'static mut [u16] {
    Box::leak(vec![0u16; WIDTH * HEIGHT].into_boxed_slice())
}

/// Prints text widths that the layout constants in `render.rs` depend on.
fn print_metrics() {
    use gauge_core::font::{GAUGE_NAME, LABEL, READOUT, READOUT_SMALL};
    println!(
        "READOUT: cap {} | '0' adv {} | '\u{2212}' adv {} | \"167\" w {} | \"\u{2212}12\" w {}",
        READOUT.cap_height,
        READOUT.width("0"),
        READOUT.width("\u{2212}"),
        READOUT.width("167"),
        READOUT.width("\u{2212}12")
    );
    println!("READOUT_SMALL: cap {} | \".4\" w {}", READOUT_SMALL.cap_height, READOUT_SMALL.width(".4"));
    println!("LABEL: \"PSI\" w {} | GAUGE_NAME: \"OIL TEMP\" w {}", LABEL.width("PSI"), GAUGE_NAME.width("OIL TEMP"));
}

/// Runs the app in demo mode for one 30 s period at 30 fps, writing frames.
fn sweep(renderer: &mut Renderer, fb: &mut [u16]) {
    let dir = out_dir().join("sweep");
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = App::new(Saved { active: Some(GaugeKind::Boost), ..Saved::default() }, DISPLAY, leak_pixels());
    app.set_demo(true, 0);
    renderer.invalidate();
    let rd = Readings::default();
    let mut dirty_px = 0u64;
    for frame in 0..=900u64 {
        let t = frame * 1000 / 30;
        let d = app.frame(t, &rd, renderer, &mut Canvas::new(fb, WIDTH, HEIGHT));
        dirty_px += d.as_slice().iter().map(|r| (r.width() * r.height()) as u64).sum::<u64>();
        if frame % 30 == 0 {
            write_png(&dir.join(format!("t{:02}.png", frame / 30)), fb, WIDTH, HEIGHT, true);
        }
    }
    println!("sweep: average dirty area {} px/frame", dirty_px / 901);
}

fn to_rgb(px: &[u16], width: usize, height: usize, round_mask: bool, hide_outside: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(width * height * 3);
    let (cx, cy, r) = (width as f32 / 2.0, height as f32 / 2.0, width.min(height) as f32 / 2.0);
    for y in 0..height {
        for x in 0..width {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let (r8, g8, b8) = color::to_rgb888(px[y * width + x]);
            if round_mask && dx * dx + dy * dy > r * r {
                // Outside the round panel: show faintly, on a mid grey, or
                // not at all.
                let (r8, g8, b8) = if hide_outside { (0, 0, 0) } else { (r8, g8, b8) };
                out.extend([60 + r8 / 8, 60 + g8 / 8, 64 + b8 / 8]);
            } else {
                out.extend([r8, g8, b8]);
            }
        }
    }
    out
}

fn write_png(path: &Path, px: &[u16], width: usize, height: usize, round_mask: bool) {
    let rgb = to_rgb(px, width, height, round_mask, false);
    write_rgb_png(path, &rgb, width, height);
}

fn write_rgb_png(path: &Path, rgb: &[u8], width: usize, height: usize) {
    let file = BufWriter::new(File::create(path).expect("create png"));
    let mut enc = png::Encoder::new(file, width as u32, height as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().expect("png header");
    w.write_image_data(rgb).expect("png data");
}

/// `shots` at half size in a grid `cols` wide: all of them for reviewing at a
/// glance, or the README's few, with nothing showing outside the round panel.
fn write_sheet(file: &str, shots: &[&(String, Vec<u16>)], cols: usize, hide_outside: bool) {
    let (tw, th) = (WIDTH / 2, HEIGHT / 2);
    let rows = shots.len().div_ceil(cols);
    let (sw, sh) = (cols * tw, rows * th);
    let mut sheet = vec![32u8; sw * sh * 3];
    for (n, (_, px)) in shots.iter().enumerate() {
        let rgb = to_rgb(px, WIDTH, HEIGHT, true, hide_outside);
        let (ox, oy) = ((n % cols) * tw, (n / cols) * th);
        for y in 0..th {
            for x in 0..tw {
                // 2×2 box filter.
                for c in 0..3 {
                    let s: u32 = [(0, 0), (1, 0), (0, 1), (1, 1)]
                        .iter()
                        .map(|(dx, dy)| rgb[((2 * y + dy) * WIDTH + 2 * x + dx) * 3 + c] as u32)
                        .sum();
                    sheet[((oy + y) * sw + ox + x) * 3 + c] = (s / 4) as u8;
                }
            }
        }
    }
    write_rgb_png(&out_dir().join(file), &sheet, sw, sh);
}
