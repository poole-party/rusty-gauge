//! The frame loop every board runs once its hardware is up: touch gestures in,
//! a frame drawn and shown at a steady rate, stats logged every 10 s.

use core::sync::atomic::Ordering;

use embassy_time::{Duration, Instant, Ticker};
use gauge_core::{HEIGHT, WIDTH, app::App, brightness::Profile, canvas::Canvas, gauges::GaugeKind, geom::SCREEN, menu::{MenuItem, Page}, render::Renderer, saved::Saved, touch::{Gesture, Move}};
use log::{info, warn};

use crate::{can, panel::Panel, psram::alloc_pixels, sensors, settings::Settings, touch::GESTURES};

/// UI frame rate.
const FPS: u64 = 30;
/// One frame's time: the ticker's period, and each pass's budget.
const FRAME: Duration = Duration::from_hz(FPS);

/// Start-up choices the board makes (usually from its cargo features).
pub struct Options {
    /// What the board's display needs from the brightness, and its two levels
    /// until others are saved. Applied after the first frame is shown.
    pub display: Profile,
    /// Start with demo mode on.
    pub boot_demo: bool,
    /// Keep the menu open and scroll it by itself, to time scroll frames.
    pub scroll_bench: bool,
}

/// Runs the gauge forever with the settings `saved` in flash: on the active
/// gauge (oil temp until one is saved), with its hot swap gauge, SHIFT SHOW and
/// two brightness levels.
pub async fn run(panel: &mut impl Panel, mut settings: Settings, saved: Saved, opts: Options) -> ! {
    let mut renderer = Renderer::new(alloc_pixels(), alloc_pixels());
    let mut app = App::new(saved, opts.display, alloc_pixels());
    info!("starting on {:?}, hot swap {:?}, shift show {:?}, brightness {}, {} with the headlights on", app.active(), app.hot_swap(), app.shift_show(), app.brightness().label(), app.dimmed().label());
    if opts.boot_demo {
        app.set_demo(true, Instant::now().as_millis());
    }

    let mut ticker = Ticker::every(FRAME);
    let mut stats = FrameStats::default();
    // What the panel's brightness was last set to; nothing until the first
    // frame is shown.
    let mut panel_pct = None;
    let mut bench_frame = 0u32;
    loop {
        let loop_started = Instant::now();
        let now = loop_started.as_millis();
        if opts.scroll_bench {
            scroll_bench(&mut app, bench_frame, now);
            bench_frame += 1;
        }
        while let Ok(gesture) = GESTURES.try_receive() {
            match gesture {
                Gesture::Tap { x, y } => {
                    info!("tap at ({x}, {y})");
                    for setting in app.tap(x, y, now).into_iter().flatten() {
                        info!("saving {setting:?}");
                        // The flash write stalls PSRAM; on an RGB panel it can
                        // upset the current frame, and the next re-aligns it.
                        settings.save(setting);
                    }
                }
                Gesture::LongPress { x, y } => {
                    info!("long press at ({x}, {y})");
                    app.long_press(now);
                }
                Gesture::Drag(m) => app.drag(m, now),
                Gesture::Press { x, y } => app.press(x, y, now),
                Gesture::Release => app.release(now),
            }
        }

        let readings = sensors::latest();
        let started = Instant::now();
        let dirty = app.frame(now, &readings, &mut renderer, &mut Canvas::new(panel.back_pixels(), WIDTH, HEIGHT));
        let render_time = started.elapsed();
        // For the CAN task: it asks the hub for the mixture only while this is set.
        can::MIXTURE_SHOWN.store(app.wants_mixture(), Ordering::Relaxed);
        // On an RGB panel this waits for the next vertical sync (up to one
        // panel frame) to swap buffers; the 1.75" waits for its TE edge.
        panel.present(dirty.as_slice()).await;
        let full_redraw = dirty.as_slice() == [SCREEN];
        let frame = Frame { render: render_time, whole: loop_started.elapsed(), full_redraw };
        stats.record(frame, now, &app, &readings, panel);

        let pct = app.panel_pct();
        if panel_pct != Some(pct) {
            panel.set_brightness(pct).await;
            panel_pct = Some(pct);
        }
        if full_redraw {
            // Drawing a new face takes a few hundred ms; don't rush through the
            // missed ticks afterwards.
            ticker.reset();
        }
        ticker.next().await;
    }
}

/// For `scroll_bench`: the real menu pages are short, so the bench opens a
/// long page of its own.
static BENCH: Page = Page {
    rows: &[
        MenuItem::PickActive(GaugeKind::Boost),
        MenuItem::PickActive(GaugeKind::OilTemp),
        MenuItem::PickActive(GaugeKind::Coolant),
        MenuItem::PickActive(GaugeKind::IntakeTemp),
        MenuItem::PickActive(GaugeKind::Mixture),
        MenuItem::PickActive(GaugeKind::Tach),
        MenuItem::PickActive(GaugeKind::Boost),
        MenuItem::PickActive(GaugeKind::OilTemp),
        MenuItem::PickActive(GaugeKind::Coolant),
        MenuItem::PickActive(GaugeKind::IntakeTemp),
        MenuItem::PickActive(GaugeKind::Mixture),
        MenuItem::PickActive(GaugeKind::Tach),
    ],
};

/// For `scroll_bench`: keeps the menu open on [`BENCH`], as if a finger were
/// on it, and drags it 12 px a frame (a brisk swipe) through the selector,
/// turning every 30 frames.
fn scroll_bench(app: &mut App, frame: u32, now: u64) {
    if !app.menu_open() {
        app.open_menu(&BENCH, now);
        app.press(WIDTH as i32 / 2, HEIGHT as i32 / 2, now);
    }
    let dy = if (frame / 30).is_multiple_of(2) { -12 } else { 12 };
    app.drag(Move { x: WIDTH as i32 / 2, y: HEIGHT as i32 / 2, dy }, now);
}

/// One pass of the frame loop, for [`FrameStats`].
struct Frame {
    /// Drawing the frame (`App::frame`).
    render: Duration,
    /// The whole pass: gestures, drawing and presenting it. Over the frame
    /// period, the loop falls behind.
    whole: Duration,
    full_redraw: bool,
}

/// Logs render timing and the gauge state every few seconds. In demo mode it
/// also logs when the sweep reaches each end, to check the 30 s period.
///
/// Full redraws (a new face after a gauge switch, the menu opening or closing)
/// are timed separately: they are one-off pauses, not the steady frame rate.
#[derive(Default)]
struct FrameStats {
    frames: u32,
    total_us: u64,
    worst_us: u64,
    full_redraws: u32,
    full_worst_us: u64,
    /// The slowest whole pass of the loop, full redraws aside.
    loop_worst_us: u64,
    /// How long that pass spent drawing; the rest was presenting.
    loop_worst_render_us: u64,
    last_log_ms: u64,
    last_value: Option<f32>,
    /// Direction of the demo sweep, once known: `true` while rising.
    rising: Option<bool>,
    gauge: Option<GaugeKind>,
}

impl FrameStats {
    fn record(&mut self, frame: Frame, now_ms: u64, app: &App, readings: &gauge_core::app::Readings, panel: &mut impl Panel) {
        let us = frame.render.as_micros();
        if frame.full_redraw {
            self.full_redraws += 1;
            self.full_worst_us = self.full_worst_us.max(us);
        } else {
            self.frames += 1;
            self.total_us += us;
            self.worst_us = self.worst_us.max(us);
            let whole = frame.whole.as_micros();
            if whole > self.loop_worst_us {
                self.loop_worst_us = whole;
                self.loop_worst_render_us = us;
            }
        }

        let value = app.value(now_ms, readings);
        if !app.demo() || self.gauge != Some(app.gauge()) {
            self.gauge = Some(app.gauge());
            self.rising = None;
        } else if let (Some(prev), Some(v)) = (self.last_value, value)
            && v != prev
        {
            let rising = v > prev;
            if self.rising == Some(!rising) {
                info!("demo sweep turned at {} ms (value {v:.1})", now_ms);
            }
            self.rising = Some(rising);
        }
        self.last_value = value;

        if now_ms.saturating_sub(self.last_log_ms) >= 10_000 {
            // Taken outside `info!`, whose arguments aren't evaluated when the
            // log level hides the line: the counters must still reset.
            let panel_stats = panel.stats_since_last();
            info!(
                "{:?}: value {:?} | oil {:?} °F, boost {:?} psi (MAP {:?}, baro {:?} kPa), {:?} rpm, coolant {:?} °F, intake {:?} °F, afr {:?}, headlights {:?} | render avg {} us, worst {} us | {} full redraws, slowest {} us | {} | loop worst {} us (drawing {} us), {} frames",
                app.gauge(),
                value,
                readings.oil_temp_f,
                readings.boost_psi(),
                readings.map_kpa,
                readings.baro_kpa,
                readings.rpm,
                readings.coolant_f,
                readings.intake_f,
                readings.afr,
                readings.headlights,
                self.total_us / self.frames.max(1) as u64,
                self.worst_us,
                self.full_redraws,
                self.full_worst_us,
                panel_stats,
                self.loop_worst_us,
                self.loop_worst_render_us,
                self.frames + self.full_redraws,
            );
            if self.loop_worst_us > FRAME.as_micros() {
                warn!("a pass of the frame loop (drawing and presenting) took longer than the {FPS} fps budget");
            }
            *self = Self {
                last_log_ms: now_ms,
                last_value: self.last_value,
                rising: self.rising,
                gauge: self.gauge,
                ..Default::default()
            };
        }
    }
}
