//! Desktop simulator: renders gauge screens with the same code the firmware
//! runs and writes them to `sim/out/` as PNGs, plus a contact sheet of all of
//! them. Pixels outside the round panel are shaded so the visible area is clear.
//!
//! `cargo run -p sim` renders the standard scenarios.
//! `cargo run -p sim -- sweep` also writes every frame of a 30 s demo sweep.

use std::{fs::File, io::BufWriter, path::Path};

use gauge_core::{
    HEIGHT, WIDTH,
    app::{App, Readings},
    canvas::Canvas,
    color,
    gauges::{BOOST, GaugeKind, GaugeSpec, OIL_TEMP, TACH},
    geom::SCREEN,
    menu::{self, ITEMS, Menu, MenuItem},
    px_i,
    render::{Renderer, View},
};

/// A menu longer than fits, for previewing scrolling and the fades.
static LONG_MENU: [MenuItem; 8] = [ITEMS[0], ITEMS[1], ITEMS[2], ITEMS[3], ITEMS[0], ITEMS[1], ITEMS[2], ITEMS[3]];

const OUT_DIR: &str = "sim/out";

fn main() {
    std::fs::create_dir_all(OUT_DIR).expect("create output dir");
    let mut renderer = Renderer::new(leak_pixels());
    let mut fb = vec![0u16; WIDTH * HEIGHT];
    let mut shots: Vec<(String, Vec<u16>)> = Vec::new();

    let gauge_shots: [(&GaugeSpec, &str, Option<f32>, bool); 15] = [
        (&OIL_TEMP, "oil_120", Some(120.0), false),
        (&OIL_TEMP, "oil_167", Some(167.0), false),
        (&OIL_TEMP, "oil_265", Some(265.0), false),
        (&OIL_TEMP, "oil_300", Some(300.0), false),
        (&OIL_TEMP, "oil_fault", None, false),
        (&BOOST, "boost_-15", Some(-15.0), false),
        (&BOOST, "boost_-5.2", Some(-5.2), false),
        (&BOOST, "boost_0", Some(0.0), false),
        (&BOOST, "boost_4.5", Some(4.5), false),
        (&BOOST, "boost_10", Some(10.0), false),
        (&BOOST, "boost_demo", Some(-12.4), true),
        (&TACH, "tach_850", Some(850.0), false),
        (&TACH, "tach_4200", Some(4200.0), false),
        (&TACH, "tach_7300", Some(7300.0), false),
        (&TACH, "tach_fault", None, false),
    ];
    for (spec, name, value, demo) in gauge_shots {
        renderer.invalidate();
        let mut cv = Canvas::new(&mut fb, WIDTH, HEIGHT);
        renderer.draw(&mut cv, spec, View::new(spec, value, value, demo));
        shots.push((name.to_string(), fb.clone()));
    }

    // The menu, drawn by the real app state machine.
    let mut app = App::new(GaugeKind::OilTemp, leak_pixels());
    let rd = Readings { oil_temp_f: Some(212.0), boost_psi: Some(-9.8), rpm: Some(3000.0) };
    renderer.invalidate();
    app.frame(0, &rd, &mut renderer, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
    app.tap(WIDTH as i32 / 2, HEIGHT as i32 / 2, 10);
    app.frame(20, &rd, &mut renderer, &mut Canvas::new(&mut fb, WIDTH, HEIGHT));
    shots.push(("menu".to_string(), fb.clone()));

    // A longer menu scrolled partway, with options fading out at both limits.
    renderer.invalidate();
    let mut cv = Canvas::new(&mut fb, WIDTH, HEIGHT);
    renderer.draw(&mut cv, &OIL_TEMP, View::new(&OIL_TEMP, Some(212.0), Some(212.0), false));
    let mut long = Menu::with_items(&LONG_MENU, GaugeKind::OilTemp);
    long.drag(-px_i(130.0));
    menu::dim(&mut cv);
    long.draw(&mut cv, &mut menu::Labels::new(), GaugeKind::OilTemp, false, &[SCREEN]);
    shots.push(("menu_scrolled".to_string(), fb.clone()));

    print_metrics();

    for (name, px) in &shots {
        write_png(&Path::new(OUT_DIR).join(format!("{name}.png")), px, WIDTH, HEIGHT, true);
    }
    write_contact_sheet(&shots);
    println!("wrote {} screens to {OUT_DIR}/", shots.len());

    if std::env::args().any(|a| a == "sweep") {
        sweep(&mut renderer, &mut fb);
    }
}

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
    let dir = Path::new(OUT_DIR).join("sweep");
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = App::new(GaugeKind::Boost, leak_pixels());
    app.tap(0, 0, 0);
    let (x, y) = app.menu_button(MenuItem::Demo).expect("DEMO in view");
    app.tap(x, y, 0); // DEMO on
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

fn to_rgb(px: &[u16], width: usize, height: usize, round_mask: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(width * height * 3);
    let (cx, cy, r) = (width as f32 / 2.0, height as f32 / 2.0, width.min(height) as f32 / 2.0);
    for y in 0..height {
        for x in 0..width {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let (r8, g8, b8) = color::to_rgb888(px[y * width + x]);
            if round_mask && dx * dx + dy * dy > r * r {
                // Outside the round panel: show faintly, on a mid grey.
                out.extend([60 + r8 / 8, 60 + g8 / 8, 64 + b8 / 8]);
            } else {
                out.extend([r8, g8, b8]);
            }
        }
    }
    out
}

fn write_png(path: &Path, px: &[u16], width: usize, height: usize, round_mask: bool) {
    let rgb = to_rgb(px, width, height, round_mask);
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

/// All screens at half size in a grid, for reviewing at a glance.
fn write_contact_sheet(shots: &[(String, Vec<u16>)]) {
    let cols = 4;
    let (tw, th) = (WIDTH / 2, HEIGHT / 2);
    let rows = shots.len().div_ceil(cols);
    let (sw, sh) = (cols * tw, rows * th);
    let mut sheet = vec![32u8; sw * sh * 3];
    for (n, (_, px)) in shots.iter().enumerate() {
        let rgb = to_rgb(px, WIDTH, HEIGHT, true);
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
    write_rgb_png(&Path::new(OUT_DIR).join("contact_sheet.png"), &sheet, sw, sh);
}
