//! Rusty Gauge: oil temperature, boost, tachometer, coolant temperature,
//! intake air temperature and mixture gauges for the Waveshare
//! ESP32-S3-Touch-AMOLED-1.75 (466×466 round AMOLED, CO5300 over QSPI).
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
//! - The oil temperature probe is on the hub, not here.
//! - CAN: pin 5 (U0RXD, GPIO44, marked RXD) to the transceiver's R, pin 7
//!   (GPIO17) to its D with a 4.7 kΩ pull-up from D to 3V3, and the header's
//!   3V3 and GND. GPIO17 stays an input, the pull-up holding D recessive, until
//!   the CAN task asks the hub for the mixture (normal mode); see `can.rs` for
//!   the transceiver's Rs. Not GPIO18: the GPS version's GPS module drives it.
//!   The log stays on USB.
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
use gauge_core::{brightness::{Brightness, Profile}, pixel_shift::PixelShift};
use gauge_firmware::{
    can::{self, CanPins}, co5300::Co5300Panel, gauge_loop::Options, i2c::I2cBus, settings::Settings,
};
use log::info;
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();

/// The display's brightness: 60%, and 30% while the headlights are on, until
/// other levels are saved. An AMOLED's pixels wear, so the menu warns about the
/// levels that risk burn-in.
const DISPLAY: Profile =
    Profile { default: Brightness::from_pct(60).unwrap(), default_dimmed: Brightness::from_pct(30).unwrap(), min_panel_pct: 5, burns_in: true };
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
    let saved = settings.load();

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
        gauge_firmware::test_pattern::show(&mut panel, DISPLAY.panel_pct(DISPLAY.default)).await;
    }

    // Burn-in protection: move the picture a little every 90 s, from a
    // different starting point each boot. Without an entropy source (no
    // radio here) the RNG is only pseudo-random and could give the same start
    // every boot, so the TRNG source runs on ADC1 just long enough for the
    // seed.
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

    // Engine RPM, coolant and intake air temperature, and boost from the CAN
    // bus, oil temperature and the mixture from the hub.
    let can_pins = CanPins { twai: peripherals.TWAI0, rx: peripherals.GPIO44.into(), tx: Some(peripherals.GPIO17.into()), tx_name: "GPIO17", log_tx: None };
    spawner.spawn(can::can_task(can_pins).expect("spawn CAN task"));

    let opts = Options {
        display: DISPLAY,
        boot_demo: cfg!(feature = "boot-demo"),
        scroll_bench: cfg!(feature = "scroll-bench"),
    };
    gauge_firmware::gauge_loop::run(&mut panel, settings, saved, opts).await
}
