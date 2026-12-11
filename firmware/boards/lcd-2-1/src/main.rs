//! Rusty Gauge: oil temperature, boost, tachometer, coolant temperature and
//! intake air temperature gauges for the Waveshare ESP32-S3-Touch-LCD-2.1.
//!
//! Bring-up order matters on this board: the TCA9554 expander must be set up
//! first because it holds the panel and touch controller in reset and drives
//! the panel's chip select; the ST7701S is then configured over its 3-wire SPI
//! port before the RGB stream starts.
//!
//! Wiring:
//! - Sensors: an ADS1115 on the 4-pin I2C connector (SDA GPIO15, SCL GPIO7),
//!   because this board has no free analog pins. It answers at 0x48 (ADDR to
//!   GND). The bus also carries the touch controller (0x15), the I/O expander
//!   (0x20), the RTC (0x51) and the IMU (0x6B).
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

use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_executor::Spawner;
use embassy_sync::mutex::Mutex;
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
use gauge_core::gauges::GaugeKind;
use gauge_firmware::{
    can,
    cst820::Cst820,
    gauge_loop::Options,
    i2c::I2cBus,
    rgb::{self as display, Display},
    sensors::{self, Ads1115},
    settings::Settings,
    tca9554::Tca9554,
    touch,
};
use log::info;
use static_cell::StaticCell;

use crate::panel::Lcd21Panel;

esp_bootloader_esp_idf::esp_app_desc!();

/// Backlight brightness, percent.
const BACKLIGHT_PCT: u8 = 85;

static I2C_BUS: StaticCell<I2cBus> = StaticCell::new();

// The panel size comes from this folder's `.cargo/config.toml`; building from
// anywhere else could build for another panel.
const _: () = assert!(
    gauge_core::WIDTH == 480 && gauge_core::HEIGHT == 480,
    "lcd-2-1 has a 480x480 panel: build it from firmware/boards/lcd-2-1, whose .cargo/config.toml sets GAUGE_PANEL_SIZE"
);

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

    // Read the saved gauges before the display starts streaming: flash access
    // stalls PSRAM, which would disturb the panel.
    let mut settings = Settings::new(FlashStorage::new(peripherals.FLASH).multicore_auto_park());
    let saved = settings.load();
    let start_gauge = saved.active.unwrap_or(GaugeKind::OilTemp);
    info!("starting on {start_gauge:?}, hot swap {:?}", saved.hot_swap);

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
    let display = Display::new(dpi);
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

    let mut panel = Lcd21Panel::new(display, backlight);

    if cfg!(feature = "test-pattern") {
        gauge_firmware::test_pattern::show(&mut panel, BACKLIGHT_PCT).await;
    }

    // Touch controller.
    expander.pulse_low(exio::TP_RST, 10, 50).await.expect("touch reset");
    let touch_int = Input::new(peripherals.GPIO16, InputConfig::default().with_pull(Pull::Up));
    spawner.spawn(touch_task(Cst820::new(I2cDevice::new(bus)), touch_int).expect("spawn touch task"));

    // Oil temperature through the ADS1115.
    spawner.spawn(sensor_task(Ads1115::new(I2cDevice::new(bus), Ads1115::DEFAULT_ADDR)).expect("spawn sensor task"));

    // Engine RPM, coolant and intake air temperature, and boost from the CAN bus.
    spawner.spawn(can::can_task(can::start(peripherals.TWAI0, peripherals.GPIO44)).expect("spawn CAN task"));

    let opts = Options {
        brightness_pct: BACKLIGHT_PCT,
        boot_demo: cfg!(feature = "boot-demo"),
        scroll_bench: cfg!(feature = "scroll-bench"),
    };
    gauge_firmware::gauge_loop::run(&mut panel, settings, start_gauge, saved.hot_swap, opts).await
}

/// Follows the touch controller. Embassy tasks can't be generic, so each
/// board wraps the shared loop for its own controller.
#[embassy_executor::task]
async fn touch_task(touch: Cst820, int: Input<'static>) {
    touch::run(touch, int).await
}

/// Samples the sensors through the ADS1115 (the shared loop, wrapped for the
/// same reason as `touch_task`).
#[embassy_executor::task]
async fn sensor_task(adc: Ads1115) {
    sensors::run(adc).await
}
