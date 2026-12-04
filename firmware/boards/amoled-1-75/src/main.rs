//! Rusty Gauge: oil temperature, boost, tachometer and coolant temperature
//! gauges for the Waveshare ESP32-S3-Touch-AMOLED-1.75 (466×466 round AMOLED,
//! CO5300 over QSPI).
//!
//! Bring-up: PSRAM, the saved gauge, the I2C bus, then the panel (reset, init
//! with brightness at zero), the first frame, and only then brightness. The
//! touch controller (CST9217 at 0x5A: reset GPIO40, interrupt GPIO11) is reset
//! in its own task, alongside the first frame.
//!
//! The I2C bus (SDA GPIO15, SCL GPIO14) also carries the TCA9554 (0x20) and
//! the AXP2101 (0x34), both left at their power-on defaults.
//!
//! Wiring, on the 8-pin header:
//! - Oil temp: thermistor from 3V3 to GPIO16, 4.7 kΩ from GPIO16 to GND (read
//!   with the ESP32's own ADC2; the rail isn't measured, 3.30 V is assumed).
//! - Boost: the MAP sensor through three 1 kΩ resistors in series to GND,
//!   tapped after the first, so GPIO17 sees 2/3 of its output.
//! - CAN: the transceiver's RXD to GPIO44 (marked RXD).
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

mod panel;
mod touch;

use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_executor::Spawner;
use embassy_sync::mutex::Mutex;
use esp_backtrace as _;
use esp_hal::{
    clock::CpuClock,
    gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull},
    i2c::master::{self as i2c, I2c},
    peripherals::{GPIO16, GPIO17},
    psram::{Psram, PsramConfig, PsramMode, SpiRamFreq},
    rng::{Trng, TrngSource},
    spi::{
        Mode,
        master::{Config, Spi},
    },
    time::Rate,
    timer::timg::TimerGroup,
};
use esp_storage::FlashStorage;
use gauge_core::{gauges::GaugeKind, pixel_shift::PixelShift};
use gauge_firmware::{
    can, co5300::Co5300Panel, esp_adc::EspAdc2, gauge_loop::Options, i2c::I2cBus, sensors, settings::Settings,
};
use log::info;
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();

/// Display brightness, percent.
const BRIGHTNESS_PCT: u8 = 60;
/// QSPI clock for the panel.
const QSPI_MHZ: u32 = 80;

static I2C_BUS: StaticCell<I2cBus> = StaticCell::new();

// The panel size comes from this folder's `.cargo/config.toml`; building from
// anywhere else could build for another panel.
const _: () = assert!(
    gauge_core::WIDTH == 466 && gauge_core::HEIGHT == 466,
    "amoled-1-75 has a 466x466 panel: build it from firmware/boards/amoled-1-75, whose .cargo/config.toml sets GAUGE_PANEL_SIZE"
);

#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    esp_println::logger::init_logger_from_env();
    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));

    // Internal RAM first, so ordinary allocations (including the renderer's
    // ~100 KB of segment masks and the panel's bounce buffer) stay out of
    // PSRAM, where atomics don't work on the ESP32-S3. Large buffers are put
    // in PSRAM explicitly.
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

    let mut settings = Settings::new(FlashStorage::new(peripherals.FLASH).multicore_auto_park());
    let start_gauge = settings.load().unwrap_or(GaugeKind::OilTemp);
    info!("starting on {start_gauge:?}");

    // The shared I2C bus, for touch. The expander and PMIC on it are left alone.
    let i2c = I2c::new(peripherals.I2C0, i2c::Config::default().with_frequency(Rate::from_khz(400)))
        .expect("I2C config")
        .with_sda(peripherals.GPIO15)
        .with_scl(peripherals.GPIO14)
        .into_async();
    let bus: &'static I2cBus = I2C_BUS.init(Mutex::new(i2c));

    // The panel on QSPI.
    let spi = Spi::new(peripherals.SPI2, Config::default().with_frequency(Rate::from_mhz(QSPI_MHZ)).with_mode(Mode::_0))
        .expect("SPI config")
        .with_sck(peripherals.GPIO38)
        .with_cs(peripherals.GPIO12)
        .with_sio0(peripherals.GPIO4)
        .with_sio1(peripherals.GPIO5)
        .with_sio2(peripherals.GPIO6)
        .with_sio3(peripherals.GPIO7)
        .with_dma(peripherals.DMA_CH0)
        .into_async();
    let reset = Output::new(peripherals.GPIO39, Level::High, OutputConfig::default());
    // Tearing effect: high while the panel isn't scanning out.
    let te = Input::new(peripherals.GPIO13, InputConfig::default());
    let mut panel = Co5300Panel::new(spi, reset, te, panel::GAP, panel::INIT).await.expect("CO5300 init");
    info!("panel ready, QSPI at {QSPI_MHZ} MHz");

    if cfg!(feature = "test-pattern") {
        gauge_firmware::test_pattern::show(&mut panel, BRIGHTNESS_PCT).await;
    }

    // Burn-in protection: move the picture a little every 90 s, from a
    // different starting point each boot. Without an entropy source (no
    // radio here) the RNG is only pseudo-random and could give the same start
    // every boot, so the TRNG source runs on ADC1 just long enough for the
    // seed. It ends before ADC2 is set up below, since the two ADCs share the
    // SAR controller.
    let seed = {
        let _entropy = TrngSource::new(peripherals.RNG, peripherals.ADC1);
        let trng = Trng::try_new().expect("TRNG source is running");
        trng.random()
    };
    panel.enable_pixel_shift(PixelShift::new(seed));

    // Touch: the task resets the controller while the first frame is drawn.
    let touch_reset = Output::new(peripherals.GPIO40, Level::High, OutputConfig::default());
    let touch_int = Input::new(peripherals.GPIO11, InputConfig::default().with_pull(Pull::Up));
    spawner.spawn(touch::touch_task(I2cDevice::new(bus), touch_reset, touch_int).expect("spawn touch task"));

    // Oil temperature and boost through ADC2.
    let adc = EspAdc2::new(peripherals.ADC2, peripherals.GPIO16, peripherals.GPIO17);
    spawner.spawn(sensor_task(adc).expect("spawn sensor task"));

    // Engine RPM and coolant temperature from the CAN bus.
    spawner.spawn(can::can_task(can::start(peripherals.TWAI0, peripherals.GPIO44)).expect("spawn CAN task"));

    let opts = Options {
        brightness_pct: BRIGHTNESS_PCT,
        boot_demo: cfg!(feature = "boot-demo"),
        scroll_bench: cfg!(feature = "scroll-bench"),
    };
    gauge_firmware::gauge_loop::run(&mut panel, settings, start_gauge, opts).await
}

/// Samples the sensors through ADC2. Embassy tasks can't be generic, so each
/// board wraps the shared loop for its own sensor source.
#[embassy_executor::task]
async fn sensor_task(adc: EspAdc2<GPIO16<'static>, GPIO17<'static>>) {
    sensors::run(adc).await
}
