//! Rusty Gauge: oil temperature, boost, tachometer and coolant temperature
//! gauges for the Waveshare ESP32-S3-Touch-AMOLED-1.75 (466×466 round AMOLED,
//! CO5300 over QSPI).
//!
//! Bring-up: PSRAM, the saved gauge, then the panel (reset, init with
//! brightness at zero), the first frame, and only then brightness.
//!
//! Not yet wired up on this board: touch (CST9217) comes next, then the
//! sensors (the ESP32's own ADC on GPIO16/17) and CAN (GPIO44). Until then the
//! gauge shows `- -`.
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

use embassy_executor::Spawner;
use esp_backtrace as _;
use esp_hal::{
    clock::CpuClock,
    gpio::{Level, Output, OutputConfig},
    psram::{Psram, PsramConfig, PsramMode, SpiRamFreq},
    spi::{
        Mode,
        master::{Config, Spi},
    },
    time::Rate,
    timer::timg::TimerGroup,
};
use esp_storage::FlashStorage;
use gauge_core::gauges::GaugeKind;
use gauge_firmware::{co5300::Co5300Panel, gauge_loop::Options, settings::Settings};
use log::info;

esp_bootloader_esp_idf::esp_app_desc!();

/// Display brightness, percent.
const BRIGHTNESS_PCT: u8 = 60;
/// QSPI clock for the panel.
const QSPI_MHZ: u32 = 80;

// The panel size comes from this folder's `.cargo/config.toml`; building from
// anywhere else could build for another panel.
const _: () = assert!(
    gauge_core::WIDTH == 466 && gauge_core::HEIGHT == 466,
    "amoled-1-75 has a 466x466 panel: build it from firmware/boards/amoled-1-75, whose .cargo/config.toml sets GAUGE_PANEL_SIZE"
);

#[esp_rtos::main]
async fn main(_spawner: Spawner) -> ! {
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
    let mut panel = Co5300Panel::new(spi, reset, panel::GAP, panel::INIT).await.expect("CO5300 init");
    info!("panel ready, QSPI at {QSPI_MHZ} MHz");

    if cfg!(feature = "test-pattern") {
        gauge_firmware::test_pattern::show(&mut panel, BRIGHTNESS_PCT).await;
    }

    let opts = Options {
        brightness_pct: BRIGHTNESS_PCT,
        boot_demo: cfg!(feature = "boot-demo"),
        scroll_bench: cfg!(feature = "scroll-bench"),
    };
    gauge_firmware::gauge_loop::run(&mut panel, settings, start_gauge, opts).await
}
