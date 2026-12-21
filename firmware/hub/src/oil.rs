//! The oil temperature probe on ADC1.
//!
//! - **Divider:** the thermistor from 3V3 to GPIO0, a 4.7 kΩ resistor
//!   (`sensor::R_FIXED`) and 100 nF from GPIO0 to GND. A shorted probe puts
//!   the full rail on the pin, which reads as very hot oil rather than `- -`;
//!   failing toward red is acceptable.
//! - **Calibration:** esp-hal's eFuse curve calibration (`AdcCalCurve`) gives
//!   millivolts. 11 dB attenuation is good to about 3.1 V.
//! - **Noise:** each reading averages [`SAMPLES`] conversions.
//! - **Rail:** not measured; 3.30 V is assumed.
//! - **Faults:** a conversion that doesn't finish in [`CONVERSION_TIMEOUT`]
//!   clears the reading, so a stuck ADC shows `- -` rather than a frozen value.
//!   Its start bit is cleared too, so the next reading can start a new one.

use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::{
    Async,
    analog::adc::{Adc, AdcCalCurve, AdcConfig, AdcPin, Attenuation},
    peripherals::{ADC1, APB_SARADC, GPIO0},
};
use gauge_core::sensor::{self, Ema};

use crate::shared;

/// Conversions averaged per reading.
const SAMPLES: u32 = 16;
/// A conversion that takes longer than this has failed.
const CONVERSION_TIMEOUT: Duration = Duration::from_millis(10);
/// Time between readings.
const PERIOD: Duration = Duration::from_millis(50);
/// The filter's time constant.
const TAU_MS: f32 = 1000.0;

type Cal = AdcCalCurve<ADC1<'static>>;

/// The average of [`SAMPLES`] calibrated conversions, in volts.
async fn average_volts(adc: &mut Adc<'static, ADC1<'static>, Async>, pin: &mut AdcPin<GPIO0<'static>, ADC1<'static>, Cal>) -> Option<f32> {
    let mut sum_mv = 0u32;
    for _ in 0..SAMPLES {
        let Ok(mv) = with_timeout(CONVERSION_TIMEOUT, adc.read_oneshot(pin)).await else {
            // The ADC starts on this bit's rising edge, and esp-hal clears it only
            // when a read completes: left set, no later conversion would start.
            APB_SARADC::regs().onetime_sample().modify(|_, w| w.onetime_start().clear_bit());
            return None;
        };
        sum_mv += mv as u32;
    }
    Some(sum_mv as f32 / SAMPLES as f32 / 1000.0)
}

#[embassy_executor::task]
pub async fn oil_task(adc1: ADC1<'static>, pin: GPIO0<'static>) -> ! {
    let mut config = AdcConfig::new();
    let mut pin = config.enable_pin_with_cal::<_, Cal>(pin, Attenuation::_11dB);
    let mut adc = Adc::new(adc1, config).into_async();
    let mut ema = Ema::new(TAU_MS);
    let mut last_ms = Instant::now().as_millis();
    let mut faulted = false;

    loop {
        let volts = average_volts(&mut adc, &mut pin).await;
        let now = Instant::now().as_millis();
        if volts.is_none() != faulted {
            faulted = volts.is_none();
            if faulted {
                log::warn!("oil: ADC not answering; no oil temperature");
            } else {
                log::info!("oil: ADC answering again");
            }
        }
        let sample = volts.and_then(|v| sensor::oil_temp_f(v, sensor::NOMINAL_RAIL_V));
        let filtered = ema.update(sample, now.saturating_sub(last_ms) as f32);
        last_ms = now;
        shared::with(|s| s.oil_temp_f = filtered);
        Timer::after(PERIOD).await;
    }
}
