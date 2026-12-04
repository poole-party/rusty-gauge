//! Sensor sampling.
//!
//! Sensors sit behind [`SensorSource`] so the ADC hardware can change without
//! touching the rest of the firmware. There are two backends: the ADS1115
//! 16-bit I2C ADC here, for boards without free analog pins (the 2.1"), and
//! the ESP32-S3's own ADC2 in [`crate::esp_adc`] (the 1.75").
//!
//! ADS1115 wiring (VDD to 3V3, ADDR to GND so it answers at 0x48):
//! - AIN0: oil temp thermistor divider output (thermistor to 3V3, 4.7 kΩ
//!   fixed resistor to GND, matching `gauge_core::sensor::R_FIXED`)
//! - AIN1: MAP sensor output through three 1 kΩ resistors in series to GND,
//!   tapped after the first, so AIN1 sees 2/3 of it
//! - AIN3: the 3V3 rail, so the thermistor reading is ratiometric
//!   (optional; without it 3.30 V is assumed)

use core::cell::Cell;

use critical_section::Mutex;
use embassy_time::{Instant, Timer};
use embedded_hal_async::i2c::I2c as _;
use gauge_core::{
    app::Readings,
    sensor::{self, Ema},
};

use crate::i2c::SharedI2c;

/// The latest filtered readings, for the UI loop. The analog sensors and the
/// CAN bus each fill in their own fields.
pub static READINGS: Mutex<Cell<Readings>> =
    Mutex::new(Cell::new(Readings { oil_temp_f: None, boost_psi: None, rpm: None, coolant_f: None }));

pub fn latest() -> Readings {
    critical_section::with(|cs| READINGS.borrow(cs).get())
}

/// Changes some of the latest readings.
pub fn update(f: impl FnOnce(&mut Readings)) {
    critical_section::with(|cs| {
        let cell = READINGS.borrow(cs);
        let mut r = cell.get();
        f(&mut r);
        cell.set(r);
    });
}

/// The analog signals the gauge needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    OilTemp,
    Boost,
    Rail,
}

/// Anything that can measure the gauge's analog signals in volts.
#[allow(async_fn_in_trait, reason = "one cooperative executor; no Send futures needed")]
pub trait SensorSource {
    /// Measures `signal`. `None` if the ADC can't be read or doesn't wire that
    /// signal.
    async fn read_volts(&mut self, signal: Signal) -> Option<f32>;
}

/// Texas Instruments ADS1115, single-shot conversions at 860 samples/s with a
/// ±4.096 V range (125 µV per count).
pub struct Ads1115 {
    i2c: SharedI2c,
    addr: u8,
}

impl Ads1115 {
    pub const DEFAULT_ADDR: u8 = 0x48;
    const REG_CONVERSION: u8 = 0x00;
    const REG_CONFIG: u8 = 0x01;
    /// OS=1 (start), PGA=±4.096 V, MODE=single-shot, DR=860 SPS, comparator off.
    const CONFIG_BASE: u16 = 0x8000 | 0x0200 | 0x0100 | 0x00E0 | 0x0003;
    const VOLTS_PER_COUNT: f32 = 4.096 / 32768.0;

    pub fn new(i2c: SharedI2c, addr: u8) -> Self {
        Self { i2c, addr }
    }

    fn channel(signal: Signal) -> u16 {
        match signal {
            Signal::OilTemp => 0,
            Signal::Boost => 1,
            Signal::Rail => 3,
        }
    }

    async fn convert(&mut self, channel: u16) -> Result<f32, ()> {
        // MUX = 1xx: single-ended AINx against GND.
        let config = Self::CONFIG_BASE | ((0b100 | channel) << 12);
        let [hi, lo] = config.to_be_bytes();
        self.i2c.write(self.addr, &[Self::REG_CONFIG, hi, lo]).await.map_err(drop)?;
        // A conversion takes about 1.2 ms at 860 SPS; poll the OS bit after that.
        Timer::after_micros(1200).await;
        for _ in 0..10 {
            let mut c = [0u8; 2];
            self.i2c.write_read(self.addr, &[Self::REG_CONFIG], &mut c).await.map_err(drop)?;
            if c[0] & 0x80 != 0 {
                let mut v = [0u8; 2];
                self.i2c.write_read(self.addr, &[Self::REG_CONVERSION], &mut v).await.map_err(drop)?;
                return Ok(i16::from_be_bytes(v) as f32 * Self::VOLTS_PER_COUNT);
            }
            Timer::after_micros(200).await;
        }
        Err(())
    }
}

impl SensorSource for Ads1115 {
    async fn read_volts(&mut self, signal: Signal) -> Option<f32> {
        self.convert(Self::channel(signal)).await.ok()
    }
}

/// A measured rail outside this range means AIN3 isn't wired to 3V3.
const RAIL_VALID_V: core::ops::RangeInclusive<f32> = 3.0..=3.6;

/// Filtered state for one signal.
struct Filtered {
    ema: Ema,
    last_ms: u64,
}

impl Filtered {
    const fn new(tau_ms: f32) -> Self {
        Self { ema: Ema::new(tau_ms), last_ms: 0 }
    }

    fn update(&mut self, sample: Option<f32>, now_ms: u64) -> Option<f32> {
        let dt = now_ms.saturating_sub(self.last_ms) as f32;
        self.last_ms = now_ms;
        self.ema.update(sample, dt)
    }
}

/// Samples the sensors forever, filtering each signal and publishing the
/// readings. Each board runs it from its own task, since embassy tasks can't
/// be generic.
pub async fn run(mut adc: impl SensorSource) -> ! {
    // Boost needs to be quick; oil temp changes slowly.
    let mut boost = Filtered::new(80.0);
    let mut oil = Filtered::new(1000.0);
    let mut rail = Filtered::new(2000.0);
    // Boost gets every other conversion: roughly 200 Hz for boost, 100 Hz for
    // the others.
    const ORDER: [Signal; 4] = [Signal::Boost, Signal::OilTemp, Signal::Boost, Signal::Rail];
    let mut failures = 0u32;

    loop {
        for signal in ORDER {
            let volts = adc.read_volts(signal).await;
            let now = Instant::now().as_millis();
            failures = if volts.is_some() { 0 } else { failures + 1 };
            match signal {
                Signal::Boost => {
                    boost.update(volts.and_then(sensor::boost_psi), now);
                }
                Signal::Rail => {
                    rail.update(volts.filter(|v| RAIL_VALID_V.contains(v)), now);
                }
                Signal::OilTemp => {
                    let rail_v = rail.ema.value().unwrap_or(sensor::NOMINAL_RAIL_V);
                    oil.update(volts.and_then(|v| sensor::oil_temp_f(v, rail_v)), now);
                }
            }
        }
        update(|r| {
            r.oil_temp_f = oil.ema.value();
            r.boost_psi = boost.ema.value();
        });

        if failures >= ORDER.len() as u32 {
            // The ADC isn't answering. Back off rather than hammering it (an
            // I2C ADC shares its bus with the touch controller).
            if failures == ORDER.len() as u32 {
                log::warn!("sensor ADC not responding; gauges will show no reading");
            }
            Timer::after_millis(1000).await;
        }
    }
}
