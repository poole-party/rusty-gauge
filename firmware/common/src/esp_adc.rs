//! The ESP32-S3's own ADC as a [`SensorSource`], for boards with free analog
//! pins.
//!
//! - **ADC2:** the 1.75" board's header pins (GPIO16–18) are on ADC2. ADC2
//!   can't be used while Wi-Fi runs, and this firmware has no Wi-Fi.
//! - **Calibration:** readings go through esp-hal's eFuse curve calibration
//!   (`AdcCalCurve`), which gives millivolts.
//! - **Oil temp** uses 11 dB attenuation, good to about 3.1 V. A shorted sensor
//!   would put the full 3.3 V on the pin; the ADC saturates near 3.1 V, so it
//!   reads as very hot oil rather than `- -`. Failing toward red is acceptable.
//! - **Boost** uses 6 dB, good to about 1.75 V (about 21 psi). The gauge's
//!   +10 psi is 1.20 V at the pin, and 6 dB is more linear there than 11 dB.
//! - **Noise:** each reading averages [`SAMPLES`] conversions.
//! - **Pace:** each reading then waits [`PACE`], so the shared sampling loop
//!   runs at about the rate it does with the ADS1115 rather than spinning.
//! - **Rail:** not measured; the loop assumes 3.30 V.

use embassy_time::{Duration, Timer, with_timeout};
use esp_hal::{
    Async,
    analog::adc::{Adc, AdcCalCurve, AdcChannel, AdcConfig, AdcPin, Attenuation},
    gpio::AnalogPin,
    peripherals::ADC2,
};

use crate::sensors::{SensorSource, Signal};

/// Conversions averaged per reading.
pub const SAMPLES: u32 = 16;
/// Wait after each reading.
pub const PACE: Duration = Duration::from_millis(1);
/// A conversion that takes longer than this has failed: the reading is `None`,
/// so a stuck ADC shows `- -` rather than a frozen value.
const CONVERSION_TIMEOUT: Duration = Duration::from_millis(10);

type Cal = AdcCalCurve<ADC2<'static>>;

/// Oil temperature and boost on two ADC2 pins.
pub struct EspAdc2<OIL, BOOST> {
    adc: Adc<'static, ADC2<'static>, Async>,
    oil: AdcPin<OIL, ADC2<'static>, Cal>,
    boost: AdcPin<BOOST, ADC2<'static>, Cal>,
}

impl<OIL, BOOST> EspAdc2<OIL, BOOST>
where
    OIL: AdcChannel + AnalogPin,
    BOOST: AdcChannel + AnalogPin,
{
    pub fn new(adc2: ADC2<'static>, oil: OIL, boost: BOOST) -> Self {
        let mut config = AdcConfig::new();
        let oil = config.enable_pin_with_cal::<_, Cal>(oil, Attenuation::_11dB);
        let boost = config.enable_pin_with_cal::<_, Cal>(boost, Attenuation::_6dB);
        let adc = Adc::new(adc2, config).into_async();
        Self { adc, oil, boost }
    }
}

/// The average of [`SAMPLES`] calibrated conversions on `pin`, in volts.
async fn average_volts<PIN: AdcChannel>(
    adc: &mut Adc<'static, ADC2<'static>, Async>,
    pin: &mut AdcPin<PIN, ADC2<'static>, Cal>,
) -> Option<f32> {
    let mut sum_mv = 0u32;
    for _ in 0..SAMPLES {
        sum_mv += with_timeout(CONVERSION_TIMEOUT, adc.read_oneshot(pin)).await.ok()? as u32;
    }
    Some(sum_mv as f32 / SAMPLES as f32 / 1000.0)
}

impl<OIL: AdcChannel, BOOST: AdcChannel> SensorSource for EspAdc2<OIL, BOOST> {
    async fn read_volts(&mut self, signal: Signal) -> Option<f32> {
        let volts = match signal {
            Signal::OilTemp => average_volts(&mut self.adc, &mut self.oil).await,
            Signal::Boost => average_volts(&mut self.adc, &mut self.boost).await,
            Signal::Rail => return None,
        };
        Timer::after(PACE).await;
        volts
    }
}
