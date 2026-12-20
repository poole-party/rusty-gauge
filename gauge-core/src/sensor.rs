//! Sensor conversions, expressed in volts at the ADC input so any ADC backend
//! can feed them.

/// The thermistor's supply, assumed when the rail isn't measured.
pub const NOMINAL_RAIL_V: f32 = 3.3;

/// The fixed resistor from the sensor input to ground, in ohms. Set it to the
/// resistor you use.
///
/// 4.7 kΩ puts the warning range (about 285 °F) at mid-upper scale, well under
/// the ESP32 ADC's ~3.1 V ceiling, with about 7.6 mV per °F there.
pub const R_FIXED: f32 = 4700.0;

/// Steinhart–Hart coefficients fitted (least squares) to the sensor's 83-point
/// calibration table (in the tests below). The thermistor is on the high side
/// of a divider with an `R_FIXED` resistor to ground, so with
/// `x = V_out / V_rail` its resistance in units of 10 kΩ is
/// `r = (R_FIXED / 10 kΩ) · (1 − x) / x`, and `1/T = A + B·ln r + C·(ln r)³`.
/// The fit works in units of 10 kΩ whatever `R_FIXED` is.
pub const SH_A: f32 = 2.945_005e-3;
pub const SH_B: f32 = 2.558_579e-4;
pub const SH_C: f32 = -2.471_206e-6;

/// Divider ratios outside this range mean an open or shorted sensor. With a
/// 4.7 kΩ `R_FIXED` they correspond to colder than about −15 °C (5 °F) and
/// hotter than about 238 °C (461 °F).
pub const RATIO_OPEN: f32 = 0.005;
pub const RATIO_SHORT: f32 = 0.99;

/// Thermistor temperature in °C from the divider ratio `V_out / V_rail`.
pub fn thermistor_c(ratio: f32) -> Option<f32> {
    if !ratio.is_finite() || !(RATIO_OPEN..=RATIO_SHORT).contains(&ratio) {
        return None;
    }
    let l = libm::logf(R_FIXED / 10_000.0 * (1.0 - ratio) / ratio);
    let inv_t = SH_A + SH_B * l + SH_C * l * l * l;
    Some(1.0 / inv_t - 273.15)
}

pub fn c_to_f(c: f32) -> f32 {
    c * 9.0 / 5.0 + 32.0
}

/// Oil temperature in °F from the sensor voltage and the rail it is divided from.
pub fn oil_temp_f(sensor_v: f32, rail_v: f32) -> Option<f32> {
    if rail_v.is_nan() || rail_v <= 1.0 {
        return None;
    }
    thermistor_c(sensor_v / rail_v).map(c_to_f)
}

/// Exponential moving average with a time constant, tolerant of uneven sample spacing.
#[derive(Clone, Copy, Debug)]
pub struct Ema {
    tau_ms: f32,
    value: Option<f32>,
}

impl Ema {
    pub const fn new(tau_ms: f32) -> Self {
        Self { tau_ms, value: None }
    }

    /// Feeds a sample taken `dt_ms` after the previous one. `None` (a fault)
    /// clears the filter so the next good sample starts fresh. With no time constant each
    /// sample replaces the value.
    pub fn update(&mut self, sample: Option<f32>, dt_ms: f32) -> Option<f32> {
        self.value = match (self.value, sample) {
            (_, None) => None,
            (None, Some(x)) => Some(x),
            (Some(_), Some(x)) if self.tau_ms <= 0.0 => Some(x),
            (Some(prev), Some(x)) => {
                let k = 1.0 - libm::expf(-dt_ms.max(0.0) / self.tau_ms);
                Some(prev + k * (x - prev))
            }
        };
        self.value
    }

    pub fn value(&self) -> Option<f32> {
        self.value
    }
}

/// What the sampling loop should do after a pass over the signals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backoff {
    /// Carry on.
    None,
    /// The ADC has just stopped answering: warn, then wait.
    Start,
    /// It still isn't answering: wait.
    Continue,
}

/// Whether the ADC is answering, judged pass by pass. A pass fails when none
/// of its reads succeed. Some backends leave a signal unwired and always fail
/// its read (the 1.75" has no rail input), so one bad read in a pass isn't
/// enough; neither is one failed pass, which a single timeout can cause.
#[derive(Clone, Copy, Debug, Default)]
pub struct AdcHealth {
    failed_passes: u32,
}

impl AdcHealth {
    /// Consecutive failed passes before the loop backs off.
    pub const FAILED_PASSES_TO_BACK_OFF: u32 = 3;

    pub const fn new() -> Self {
        Self { failed_passes: 0 }
    }

    /// Records a pass in which `any_read` says whether any read succeeded.
    pub fn record_pass(&mut self, any_read: bool) -> Backoff {
        self.failed_passes = if any_read { 0 } else { self.failed_passes.saturating_add(1) };
        match self.failed_passes {
            n if n < Self::FAILED_PASSES_TO_BACK_OFF => Backoff::None,
            Self::FAILED_PASSES_TO_BACK_OFF => Backoff::Start,
            _ => Backoff::Continue,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ema_with_no_time_constant_passes_samples_through() {
        let mut e = Ema::new(0.0);
        assert_eq!(e.update(Some(10.0), 0.0), Some(10.0));
        assert_eq!(e.update(Some(14.7), 0.0), Some(14.7));
        assert_eq!(e.update(Some(12.0), 50.0), Some(12.0));
    }

    /// The oil temperature sensor's calibration table: `(ratio, °C)` pairs,
    /// with the divider ratio `V_out / V_rail` in 16-bit fixed point (65535 = 1).
    const CALIBRATION_TABLE: [(u32, f32); 83] = [
        (15250, 34.0), (15550, 35.0), (16050, 36.0), (16600, 37.0), (17150, 38.0),
        (17700, 39.0), (17950, 40.0), (18550, 41.0), (19100, 42.0), (19650, 43.0),
        (20250, 44.0), (20550, 45.0), (21150, 46.0), (21750, 47.0), (22350, 48.0),
        (22980, 49.0), (23300, 50.0), (23900, 51.0), (24500, 52.0), (25150, 53.0),
        (25450, 54.0), (26100, 55.0), (26700, 56.0), (27350, 57.0), (27650, 58.0),
        (28300, 59.0), (28900, 60.0), (29550, 61.0), (30175, 62.0), (30500, 63.0),
        (31110, 64.0), (31750, 65.0), (32050, 66.0), (33000, 67.0), (33950, 69.0),
        (34850, 71.0), (35750, 72.0), (36650, 74.0), (37550, 76.0), (38400, 77.0),
        (39250, 79.0), (40100, 81.0), (40950, 82.0), (41750, 84.0), (42550, 86.0),
        (43300, 87.0), (44050, 89.0), (44800, 91.0), (45525, 92.0), (46225, 94.0),
        (46900, 96.0), (47550, 97.0), (48200, 99.0), (48825, 101.0), (49425, 102.0),
        (50000, 104.0), (50575, 106.0), (51125, 107.0), (51650, 109.0), (52175, 111.0),
        (52650, 112.0), (53150, 114.0), (53600, 116.0), (54050, 117.0), (54475, 119.0),
        (54875, 121.0), (55275, 122.0), (55650, 124.0), (56025, 126.0), (56375, 127.0),
        (56725, 129.0), (57050, 131.0), (57360, 132.0), (57675, 134.0), (57950, 136.0),
        (58230, 137.0), (58500, 139.0), (58760, 141.0), (59020, 142.0), (59250, 144.0),
        (59480, 146.0), (59700, 147.0), (59920, 149.0),
    ];

    #[test]
    fn steinhart_hart_matches_calibration_table() {
        // The table's ratios were measured with a 10 kΩ fixed resistor; convert
        // each to the ratio the same thermistor gives with R_FIXED.
        let k = R_FIXED / 10_000.0;
        let mut worst = 0.0f32;
        for (fixed, want_c) in CALIBRATION_TABLE {
            let x10 = fixed as f32 / 65535.0;
            let r = (1.0 - x10) / x10;
            let got = thermistor_c(k / (k + r)).unwrap();
            worst = worst.max((got - want_c).abs());
        }
        assert!(worst <= 0.92, "worst error {worst} °C");
    }

    #[test]
    fn oil_temp_in_volts_matches_ratio() {
        // 91 °C in the table, as a 4.7 kΩ divider gives it: 1.674 V of 3.3 V ≈ 196 °F.
        let f = oil_temp_f(1.674, 3.3).unwrap();
        assert!((f - 196.0).abs() < 2.0, "{f}");
    }

    #[test]
    fn readings_match_the_4k7_wiring_table() {
        for (volts, want_f) in [(2.76, 300.0), (2.65, 285.0), (0.66, 120.0), (0.07, 32.0)] {
            let f = oil_temp_f(volts, 3.3).unwrap();
            assert!((f - want_f).abs() < 2.0, "{volts} V: {f} °F, want {want_f}");
        }
    }

    #[test]
    fn adc_ceiling_reads_hot_not_fault() {
        // A shorted sensor on the ESP32's ADC saturates near 3.1 V: very hot, not "- -".
        assert!(oil_temp_f(3.1, 3.3).is_some_and(|f| f > 320.0));
    }

    #[test]
    fn thermistor_faults() {
        assert_eq!(thermistor_c(0.0), None);
        assert_eq!(thermistor_c(0.001), None);
        assert_eq!(thermistor_c(1.0), None);
        assert_eq!(thermistor_c(f32::NAN), None);
        assert_eq!(oil_temp_f(1.0, 0.0), None);
    }

    #[test]
    fn ema_converges_and_resets() {
        let mut e = Ema::new(100.0);
        assert_eq!(e.update(Some(10.0), 10.0), Some(10.0));
        for _ in 0..200 {
            e.update(Some(20.0), 10.0);
        }
        assert!((e.value().unwrap() - 20.0).abs() < 1e-3);
        assert_eq!(e.update(None, 10.0), None);
        assert_eq!(e.update(Some(5.0), 10.0), Some(5.0));
    }

    #[test]
    fn one_failed_pass_doesnt_back_off() {
        // On the 1.75" the rail read always fails, so a pass with one oil
        // timeout has no good read at all. That alone mustn't back off.
        let mut h = AdcHealth::new();
        assert_eq!(h.record_pass(true), Backoff::None);
        assert_eq!(h.record_pass(false), Backoff::None);
        assert_eq!(h.record_pass(true), Backoff::None);
        // Two in a row, then a good pass: the count starts over.
        assert_eq!(h.record_pass(false), Backoff::None);
        assert_eq!(h.record_pass(false), Backoff::None);
        assert_eq!(h.record_pass(true), Backoff::None);
        assert_eq!(h.record_pass(false), Backoff::None);
    }

    #[test]
    fn backs_off_after_three_failed_passes_and_warns_once_per_outage() {
        let mut h = AdcHealth::new();
        assert_eq!(h.record_pass(true), Backoff::None);
        assert_eq!(h.record_pass(false), Backoff::None);
        assert_eq!(h.record_pass(false), Backoff::None);
        assert_eq!(h.record_pass(false), Backoff::Start);
        assert_eq!(h.record_pass(false), Backoff::Continue);
        assert_eq!(h.record_pass(false), Backoff::Continue);
        // The ADC comes back, then stops again: a new outage, warned again.
        assert_eq!(h.record_pass(true), Backoff::None);
        assert_eq!(h.record_pass(false), Backoff::None);
        assert_eq!(h.record_pass(false), Backoff::None);
        assert_eq!(h.record_pass(false), Backoff::Start);
    }

    #[test]
    fn an_adc_dead_from_boot_backs_off() {
        let mut h = AdcHealth::new();
        assert_eq!(h.record_pass(false), Backoff::None);
        assert_eq!(h.record_pass(false), Backoff::None);
        assert_eq!(h.record_pass(false), Backoff::Start);
    }
}
