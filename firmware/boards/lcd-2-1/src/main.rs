//! Rusty Gauge: oil temperature, boost, tachometer and coolant temperature
//! gauges for the Waveshare ESP32-S3-Touch-LCD-2.1.
//!
//! Bring-up order matters on this board: the TCA9554 expander must be set up
//! first because it holds the panel and touch controller in reset and drives
//! the panel's chip select; the ST7701S is then configured over its 3-wire SPI
//! port before the RGB stream starts.
//!
//! Wiring:
//! - Sensors: an ADS1115 on the 4-pin I2C connector (SDA GPIO15, SCL GPIO7),
//!   because this board has no free analog pins.
//! - CAN: the transceiver's RXD to GPIO44 (marked RXD on the 12-pin header).
//!   GPIO44 is the UART0 receive pin, an input at boot, so the boot ROM never
//!   drives it.
//!
//! Features:
//! - `test-pattern`: show color bars and alignment marks instead of the gauge
//!   (for checking a new board's wiring and timing).
//! - `boot-demo`: start with demo mode on.
//! - `scroll-bench`: open the menu and scroll it up and down by itself, so the
//!   frame stats in the log show what scrolling costs.

#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]

extern crate alloc;

mod exio;
mod panel;

use core::alloc::Layout;

use allocator_api2::alloc::Allocator;
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_executor::Spawner;
use embassy_sync::mutex::Mutex;
use embassy_time::{Duration, Instant, Ticker};
use esp_backtrace as _;
use esp_hal::{
    clock::CpuClock,
    gpio::{DriveMode, Input, InputConfig, Pull},
    i2c::master::{self as i2c, I2c},
    lcd_cam::LcdCam,
    ledc::{self, LSGlobalClkSource, Ledc, LowSpeed, channel::ChannelIFace, timer::TimerIFace},
    psram::{Psram, PsramConfig, PsramMode, SpiRamFreq},
    time::Rate,
    timer::timg::TimerGroup,
};
use esp_storage::FlashStorage;
use gauge_core::{HEIGHT, WIDTH, app::App, canvas::Canvas, gauges::GaugeKind, render::Renderer, touch::Gesture};
use log::{info, warn};
use static_cell::StaticCell;

use gauge_firmware::{
    can,
    cst820::Cst820,
    i2c::I2cBus,
    rgb::{self as display, Display},
    sensors::{self, Ads1115},
    settings::Settings,
    tca9554::Tca9554,
    touch::{self, GESTURES},
};

esp_bootloader_esp_idf::esp_app_desc!();

/// UI frame rate.
const FPS: u64 = 30;
/// Backlight brightness, percent.
const BACKLIGHT_PCT: u8 = 85;

static I2C_BUS: StaticCell<I2cBus> = StaticCell::new();

#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    esp_println::logger::init_logger_from_env();
    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));

    // Internal RAM first, so ordinary allocations (including the renderer's
    // ~100 KB of segment masks) stay out of PSRAM, where atomics don't work on
    // the ESP32-S3. Large buffers are put in PSRAM explicitly.
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 73744);
    esp_alloc::heap_allocator!(size: 112 * 1024);
    let psram = Psram::new(
        peripherals.PSRAM,
        PsramConfig { mode: PsramMode::OctalSpi, ram_frequency: SpiRamFreq::Freq80m, ..Default::default() },
    );
    esp_alloc::psram_allocator!(&psram);

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
    info!("rusty-gauge starting");

    // Read the saved gauge before the display starts streaming: flash access
    // stalls PSRAM, which would disturb the panel.
    let mut settings = Settings::new(FlashStorage::new(peripherals.FLASH).multicore_auto_park());
    let start_gauge = settings.load().unwrap_or(GaugeKind::OilTemp);
    info!("starting on {start_gauge:?}");

    // Shared I2C bus and the I/O expander.
    let i2c = I2c::new(peripherals.I2C0, i2c::Config::default().with_frequency(Rate::from_khz(400)))
        .expect("I2C config")
        .with_sda(peripherals.GPIO15)
        .with_scl(peripherals.GPIO7)
        .into_async();
    let bus: &'static I2cBus = I2C_BUS.init(Mutex::new(i2c));
    let mut expander = Tca9554::new(I2cDevice::new(bus), Tca9554::DEFAULT_ADDR, exio::INITIAL, exio::INPUTS)
        .await
        .expect("TCA9554 expander not responding");

    // Panel controller, then the RGB stream.
    panel::init(&mut expander, peripherals.GPIO1, peripherals.GPIO2).await.expect("ST7701 init");
    let mut lcd_cam = LcdCam::new(peripherals.LCD_CAM);
    lcd_cam.set_interrupt_handler(display::vsync_handler);
    let dpi = esp_hal::lcd_cam::lcd::dpi::Dpi::new(lcd_cam.lcd, peripherals.DMA_CH0, panel::dpi_config())
        .expect("DPI config")
        .with_vsync(peripherals.GPIO39)
        .with_hsync(peripherals.GPIO38)
        .with_de(peripherals.GPIO40)
        .with_pclk(peripherals.GPIO41)
        // Blue (B1–B5; B0 isn't connected)
        .with_data0(peripherals.GPIO5)
        .with_data1(peripherals.GPIO45)
        .with_data2(peripherals.GPIO48)
        .with_data3(peripherals.GPIO47)
        .with_data4(peripherals.GPIO21)
        // Green (G0–G5)
        .with_data5(peripherals.GPIO14)
        .with_data6(peripherals.GPIO13)
        .with_data7(peripherals.GPIO12)
        .with_data8(peripherals.GPIO11)
        .with_data9(peripherals.GPIO10)
        .with_data10(peripherals.GPIO9)
        // Red (R1–R5; R0 isn't connected)
        .with_data11(peripherals.GPIO46)
        .with_data12(peripherals.GPIO3)
        .with_data13(peripherals.GPIO8)
        .with_data14(peripherals.GPIO18)
        .with_data15(peripherals.GPIO17);
    let mut display = Display::new(dpi);
    panel::deselect(&mut expander).await.expect("panel deselect");

    // Backlight (GPIO6) on PWM. It is switched on after the first frame.
    let mut ledc = Ledc::new(peripherals.LEDC);
    ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);
    let mut bl_timer = ledc.timer::<LowSpeed>(ledc::timer::Number::Timer0);
    bl_timer
        .configure(ledc::timer::config::Config {
            duty: ledc::timer::config::Duty::Duty8Bit,
            clock_source: ledc::timer::LSClockSource::APBClk,
            frequency: Rate::from_khz(20),
        })
        .expect("backlight timer");
    let mut backlight = ledc.channel(ledc::channel::Number::Channel0, peripherals.GPIO6);
    backlight
        .configure(ledc::channel::config::Config { timer: &bl_timer, duty_pct: 0, drive_mode: DriveMode::PushPull })
        .expect("backlight channel");

    if cfg!(feature = "test-pattern") {
        draw_test_pattern(display.back_pixels());
        display.present(&[gauge_core::geom::SCREEN]).await;
        backlight.set_duty(BACKLIGHT_PCT).expect("backlight");
        info!("showing test pattern");
        loop {
            let before = display::StreamStats::now();
            embassy_time::Timer::after_secs(5).await;
            let s = display::StreamStats::now().since(before);
            info!("last 5 s: {} frames, {} late", s.frames, s.late);
        }
    }

    // Touch controller.
    expander.pulse_low(exio::TP_RST, 10, 50).await.expect("touch reset");
    let touch_int = Input::new(peripherals.GPIO16, InputConfig::default().with_pull(Pull::Up));
    spawner.spawn(touch::touch_task(Cst820::new(I2cDevice::new(bus)), touch_int).expect("spawn touch task"));

    // Sensors.
    spawner.spawn(
        sensors::sensor_task(Ads1115::new(I2cDevice::new(bus), Ads1115::DEFAULT_ADDR)).expect("spawn sensor task"),
    );

    // Engine RPM and coolant temperature from the CAN bus.
    spawner.spawn(can::can_task(can::start(peripherals.TWAI0, peripherals.GPIO44)).expect("spawn CAN task"));

    let mut renderer = Renderer::new(alloc_psram_pixels());
    let mut app = App::new(start_gauge, alloc_psram_pixels());
    if cfg!(feature = "boot-demo") {
        app.set_demo(true, Instant::now().as_millis());
    }

    let mut ticker = Ticker::every(Duration::from_hz(FPS));
    let mut stats = FrameStats::default();
    let mut backlight_on = false;
    let mut bench_frame = 0u32;
    loop {
        let now = Instant::now().as_millis();
        if cfg!(feature = "scroll-bench") {
            scroll_bench(&mut app, bench_frame, now);
            bench_frame += 1;
        }
        while let Ok(gesture) = GESTURES.try_receive() {
            match gesture {
                Gesture::Tap { x, y } => {
                    info!("tap at ({x}, {y})");
                    if let Some(kind) = app.tap(x, y, now) {
                        info!("switched to {kind:?}");
                        // The flash write stalls PSRAM and can upset the current frame;
                        // the next frame re-aligns the display stream.
                        settings.save(kind);
                    }
                }
                Gesture::Drag { dy } => app.drag(dy, now),
                Gesture::Press => app.press(now),
                Gesture::Release => app.release(now),
            }
        }

        let readings = sensors::latest();
        let started = Instant::now();
        let dirty = app.frame(now, &readings, &mut renderer, &mut Canvas::new(display.back_pixels(), WIDTH, HEIGHT));
        let render_time = started.elapsed();
        // Waits for the next vertical sync (up to one panel frame) to swap buffers.
        display.present(dirty.as_slice()).await;
        let full_redraw = dirty.bounds() == gauge_core::geom::SCREEN;
        stats.record(render_time, full_redraw, now, &app, &readings);

        if !backlight_on {
            backlight.set_duty(BACKLIGHT_PCT).expect("backlight");
            backlight_on = true;
        }
        if full_redraw {
            // Drawing a new face takes a few hundred ms; don't rush through the
            // missed ticks afterwards.
            ticker.reset();
        }
        ticker.next().await;
    }
}

/// For `scroll-bench`: keeps the menu open, as if a finger were on it, and
/// drags it 12 px a frame (a brisk swipe), turning every 30 frames. With more
/// options than fit, that runs it from end to end.
fn scroll_bench(app: &mut App, frame: u32, now: u64) {
    if !app.menu_open() {
        app.tap(0, 0, now);
        app.press(now);
    }
    let dy = if (frame / 30).is_multiple_of(2) { -12 } else { 12 };
    app.drag(dy, now);
}

/// A full-screen RGB565 buffer in PSRAM for the renderer's static face.
fn alloc_psram_pixels() -> &'static mut [u16] {
    let layout = Layout::array::<u16>(WIDTH * HEIGHT).expect("face layout");
    let ptr = esp_alloc::ExternalMemory.allocate_zeroed(layout).expect("PSRAM face allocation failed");
    // SAFETY: freshly allocated, zeroed, never freed.
    unsafe { core::slice::from_raw_parts_mut(ptr.as_ptr().cast::<u16>(), WIDTH * HEIGHT) }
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
    last_log_ms: u64,
    last_value: Option<f32>,
    /// Direction of the demo sweep, once known: `true` while rising.
    rising: Option<bool>,
    gauge: Option<GaugeKind>,
    stream: display::StreamStats,
}

impl FrameStats {
    fn record(&mut self, took: Duration, full_redraw: bool, now_ms: u64, app: &App, readings: &gauge_core::app::Readings) {
        let us = took.as_micros();
        if full_redraw {
            self.full_redraws += 1;
            self.full_worst_us = self.full_worst_us.max(us);
        } else {
            self.frames += 1;
            self.total_us += us;
            self.worst_us = self.worst_us.max(us);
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
            let stream = display::StreamStats::now();
            let shown = stream.since(self.stream);
            info!(
                "{:?}: value {:?} | oil {:?} °F, boost {:?} psi, {:?} rpm, coolant {:?} °F | render avg {} us, worst {} us | {} full redraws, slowest {} us | {} panel frames, {} late",
                app.gauge(),
                value,
                readings.oil_temp_f,
                readings.boost_psi,
                readings.rpm,
                readings.coolant_f,
                self.total_us / self.frames.max(1) as u64,
                self.worst_us,
                self.full_redraws,
                self.full_worst_us,
                shown.frames,
                shown.late,
            );
            if self.worst_us > 1_000_000 / FPS {
                warn!("frames are taking longer than the {FPS} fps budget");
            }
            *self = Self {
                last_log_ms: now_ms,
                last_value: self.last_value,
                rising: self.rising,
                gauge: self.gauge,
                stream,
                ..Default::default()
            };
        }
    }
}

/// Color bars, a one-pixel border circle and center cross, for checking
/// color order, alignment and that nothing drifts.
fn draw_test_pattern(px: &mut [u16]) {
    use gauge_core::color::{self, rgb};
    const BARS: [u16; 8] =
        [color::WHITE, rgb(255, 255, 0), rgb(0, 255, 255), rgb(0, 255, 0), rgb(255, 0, 255), rgb(255, 0, 0), rgb(0, 0, 255), color::BLACK];
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (dx, dy) = (x as i32 * 2 - WIDTH as i32 + 1, y as i32 * 2 - HEIGHT as i32 + 1);
            let r2 = dx * dx + dy * dy;
            let edge = (WIDTH as i32 - 3) * (WIDTH as i32 - 3);
            let on_border = r2 >= edge && r2 <= WIDTH as i32 * WIDTH as i32;
            let on_cross = x == WIDTH / 2 || y == HEIGHT / 2;
            px[y * WIDTH + x] = if on_border || on_cross {
                color::WHITE
            } else if y < HEIGHT / 2 {
                BARS[x * BARS.len() / WIDTH]
            } else {
                // Grey ramp to check for missing bits.
                let v = (x * 255 / WIDTH) as u8;
                rgb(v, v, v)
            };
        }
    }
}
