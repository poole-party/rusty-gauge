//! Rusty Gauge hub: an ESP32-C6 between the car's CAN bus and the displays. It
//! forwards the car frames the gauges use, reads the oil temperature, and
//! polls the engine computer for the mixture while a display asks.
//!
//! The board is a KLAYERS "ESP32-C6 Mini Dev Board Type B, 5~36V"
//! (ZL-ESP32-C6-Zero B), whose part number matches Waveshare's ESP32-C6-Zero-B
//! (ESP32-C6FH8, 8 MB flash, no PSRAM, USB-C on the chip's native USB). The pin
//! table here comes from Waveshare's schematic for that board, and the user's
//! board is a clone: check its silkscreen before wiring.
//!
//! Pins:
//! - GPIO0: oil temperature (ADC1_CH0). Thermistor from 3V3, 4.7 kΩ and 100 nF
//!   to GND.
//! - GPIO1: oil pressure (ADC1_CH1), reserved.
//! - GPIO2, 4, 5: spare, ADC-capable. 4 and 5 are SDIO-timing strapping pins,
//!   harmless here.
//! - GPIO3: the car transceiver's Rs, with a 1 kΩ pull-up to 3V3.
//! - GPIO22 / GPIO21: car CAN RX (transceiver R) / TX (transceiver D, with a
//!   4.7 kΩ pull-up to 3V3).
//! - GPIO17 / GPIO16: display CAN RX / TX (the board's 499 Ω in series on
//!   GPIO16 is harmless at 500 kbit/s).
//! - GPIO18 / 19 / 20: SPI MOSI / SCK / MISO, reserved for the tire radio.
//!   GPIO15 is its chip select and GPIO14 its interrupt, both reserved.
//! - Pads 6 and 23: spare.
//!
//! Power: HV_VCC from switched 12 V through a 1 A inline fuse. The board's own
//! diode, 36 V TVS and buck regulator (to 3V3 directly, 1 A) are the only
//! protection. There is no 5 V output. USB feeds the same node through its own
//! diode.
//!
//! The log goes to USB Serial/JTAG only (see Cargo.toml): GPIO16 is UART0's TX
//! by default and carries the display bus's transmit line.

#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]

mod car;
mod controller;
mod display;
mod oil;
mod shared;

use embassy_executor::Spawner;
use embassy_time::{Instant, Timer};
use esp_backtrace as _;
use esp_hal::{clock::CpuClock, rtc_cntl::SocResetReason, system, timer::timg::TimerGroup};
use log::{info, warn};

esp_bootloader_esp_idf::esp_app_desc!();

#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    esp_println::logger::init_logger_from_env();
    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));

    // gauge-core uses `alloc`.
    esp_alloc::heap_allocator!(size: 32 * 1024);

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
    info!("hub starting");
    // TIMG1's watchdog resets the core: the car task enables it and alone
    // feeds it. TIMG0 is esp-rtos's.
    if system::reset_reason() == Some(SocResetReason::CoreMwdt1) {
        warn!("hub: restarted by the watchdog");
    }
    let watchdog = TimerGroup::new(peripherals.TIMG1).wdt;

    spawner.spawn(oil::oil_task(peripherals.ADC1, peripherals.GPIO0).expect("oil task"));
    spawner.spawn(car::car_task(peripherals.TWAI0, peripherals.GPIO22, peripherals.GPIO21, peripherals.GPIO3, watchdog).expect("car task"));
    spawner.spawn(display::display_task(peripherals.TWAI1, peripherals.GPIO17, peripherals.GPIO16).expect("display task"));

    loop {
        Timer::after_secs(10).await;
        let now_ms = Instant::now().as_millis();
        let (stats, port, poll, oil_f, afr) = shared::with(|s| (s.stats, s.port, s.poller.state(now_ms), s.oil_temp_f, s.poller.afr(now_ms)));
        info!(
            "hub: forwarded {} dropped {} sent {}; display port {:?} (send failures {}); poll {:?} (requests {}, mixture replies {}, other replies {}, transmit failures {}); oil {:?} F; AFR {:?}",
            stats.forwarded, stats.dropped, stats.display_sent, port, stats.display_failures, poll, stats.requests_sent, stats.mixture_replies, stats.tester_replies, stats.transmit_failures, oil_f, afr
        );
    }
}
