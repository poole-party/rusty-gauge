//! The gauges: ranges, scales, tick marks, labels, zone colors and readout
//! formatting. Boost, the tachometer, coolant temperature and intake air
//! temperature are read off the car's CAN bus. The oil temperature (from the
//! analog probe on the hub) and the mixture (air-fuel ratio, which the hub
//! polls from the engine computer) arrive in the hub's engine frame.

use alloc::format;
use alloc::string::String;

use crate::color::{self, Color};
use crate::dial::{self, Scale};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GaugeKind {
    OilTemp,
    Boost,
    Tach,
    Coolant,
    IntakeTemp,
    Mixture,
}

impl GaugeKind {
    pub const ALL: [GaugeKind; 6] = [GaugeKind::OilTemp, GaugeKind::Boost, GaugeKind::Tach, GaugeKind::Coolant, GaugeKind::IntakeTemp, GaugeKind::Mixture];

    pub fn spec(self) -> &'static GaugeSpec {
        match self {
            GaugeKind::OilTemp => &OIL_TEMP,
            GaugeKind::Boost => &BOOST,
            GaugeKind::Tach => &TACH,
            GaugeKind::Coolant => &COOLANT,
            GaugeKind::IntakeTemp => &INTAKE_TEMP,
            GaugeKind::Mixture => &MIXTURE,
        }
    }

    /// Stable code for persisting the selection.
    pub fn to_u8(self) -> u8 {
        match self {
            GaugeKind::OilTemp => 1,
            GaugeKind::Boost => 2,
            GaugeKind::Tach => 3,
            GaugeKind::Coolant => 4,
            GaugeKind::IntakeTemp => 5,
            GaugeKind::Mixture => 6,
        }
    }

    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(GaugeKind::OilTemp),
            2 => Some(GaugeKind::Boost),
            3 => Some(GaugeKind::Tach),
            4 => Some(GaugeKind::Coolant),
            5 => Some(GaugeKind::IntakeTemp),
            6 => Some(GaugeKind::Mixture),
            _ => None,
        }
    }
}

/// A tick mark. Ticks with a label are major ticks.
pub struct Tick {
    pub value: f32,
    pub label: Option<&'static str>,
}

const fn major(value: f32, label: &'static str) -> Tick {
    Tick { value, label: Some(label) }
}

const fn minor(value: f32) -> Tick {
    Tick { value, label: None }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadoutStyle {
    /// Whole numbers, e.g. `167`.
    Integer,
    /// One decimal, with the decimal part in a smaller font: `−12` `.4`.
    Decimal,
}

/// Readout text: the main part and, for [`ReadoutStyle::Decimal`], the
/// smaller fractional part including its point.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Readout {
    pub major: String,
    pub minor: Option<String>,
}

/// Shown when the sensor reading is missing or out of range.
pub const NO_READING: &str = "- -";
const MINUS: char = '\u{2212}';

/// How a gauge shows its value on the track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Indicator {
    /// Segments lit from the anchor up to (or down to) the value.
    Bar,
    /// Only the segment the value falls in.
    Marker,
}

pub struct GaugeSpec {
    pub kind: GaugeKind,
    pub indicator: Indicator,
    pub scale: Scale,
    /// Value the bar grows from (the bottom of the range, or 0 psi for boost).
    /// Unused by a marker.
    pub anchor: f32,
    /// Values within this distance of `anchor` light nothing, so sensor noise
    /// around 0 psi doesn't flicker the first segment.
    pub deadband: f32,
    /// Segments lit even at the very bottom of the range (while the sensor works).
    pub min_lit: usize,
    pub ticks: &'static [Tick],
    /// The gauge's name, along the bottom.
    pub bottom_label: &'static str,
    /// Units, centered above the name.
    pub units: &'static str,
    pub readout: ReadoutStyle,
    /// Color of a lit segment, given the value where that segment starts.
    pub zone_color: fn(&GaugeSpec, f32) -> Color,
}

impl GaugeSpec {
    pub fn min(&self) -> f32 {
        self.scale.min()
    }

    pub fn max(&self) -> f32 {
        self.scale.max()
    }

    /// Color of segment `i` when lit.
    pub fn segment_color(&self, i: usize) -> Color {
        let start = self.scale.value(dial::boundary_deg(i));
        (self.zone_color)(self, start)
    }

    /// Lit segment range for a reading; nothing when there is no reading.
    pub fn lit(&self, value: Option<f32>) -> (usize, usize) {
        let Some(v) = value else { return (0, 0) };
        if self.indicator == Indicator::Marker {
            let i = dial::segment_at(self.scale.angle(v));
            return (i, i + 1);
        }
        let v = if (v - self.anchor).abs() < self.deadband { self.anchor } else { v };
        let (start, end) = dial::lit_range(self.scale.angle(self.anchor), self.scale.angle(v));
        if end - start < self.min_lit {
            (start, (start + self.min_lit).min(dial::SEGMENTS))
        } else {
            (start, end)
        }
    }

    pub fn format(&self, value: Option<f32>) -> Readout {
        let Some(v) = value.filter(|v| v.is_finite()) else {
            return Readout { major: String::from(NO_READING), minor: None };
        };
        match self.readout {
            ReadoutStyle::Integer => {
                let n = libm::roundf(v) as i32;
                let major = if n < 0 { format!("{MINUS}{}", -n) } else { format!("{n}") };
                Readout { major, minor: None }
            }
            ReadoutStyle::Decimal => {
                let tenths = libm::roundf(v * 10.0) as i32;
                let (neg, abs) = (tenths < 0, tenths.unsigned_abs());
                let sign = if neg { "\u{2212}" } else { "" };
                Readout { major: format!("{sign}{}", abs / 10), minor: Some(format!(".{}", abs % 10)) }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Oil temperature: 120–320 °F.

pub const OIL_MIN_F: f32 = 120.0;
pub const OIL_MAX_F: f32 = 320.0;
pub const OIL_OPERATING_F: f32 = 160.0;
pub const OIL_CAUTION_F: f32 = 260.0;
pub const OIL_DANGER_F: f32 = 285.0;

/// Color of a temperature gauge's segment starting at `start`: azure while
/// cold, then green, gold and red from each threshold up.
fn temp_zone(start: f32, operating: f32, caution: f32, danger: f32) -> Color {
    // Small tolerance so a segment starting exactly on a threshold counts as in it.
    let v = start + 0.01;
    if v >= danger {
        color::RED
    } else if v >= caution {
        color::GOLD
    } else if v >= operating {
        color::GREEN
    } else {
        color::AZURE
    }
}

fn oil_zone(_: &GaugeSpec, start: f32) -> Color {
    temp_zone(start, OIL_OPERATING_F, OIL_CAUTION_F, OIL_DANGER_F)
}

/// Numbered every 40 °F, with short ticks every 10 °F between.
static OIL_TICKS: [Tick; 21] = [
    major(120.0, "120"),
    minor(130.0),
    minor(140.0),
    minor(150.0),
    major(160.0, "160"),
    minor(170.0),
    minor(180.0),
    minor(190.0),
    major(200.0, "200"),
    minor(210.0),
    minor(220.0),
    minor(230.0),
    major(240.0, "240"),
    minor(250.0),
    minor(260.0),
    minor(270.0),
    major(280.0, "280"),
    minor(290.0),
    minor(300.0),
    minor(310.0),
    major(320.0, "320"),
];

pub static OIL_TEMP: GaugeSpec = GaugeSpec {
    kind: GaugeKind::OilTemp,
    indicator: Indicator::Bar,
    scale: Scale { points: &[(OIL_MIN_F, dial::SWEEP_START_DEG), (OIL_MAX_F, dial::SWEEP_END_DEG)] },
    anchor: OIL_MIN_F,
    deadband: 0.0,
    min_lit: 1,
    ticks: &OIL_TICKS,
    bottom_label: "OIL",
    units: "\u{b0}F",
    readout: ReadoutStyle::Integer,
    zone_color: oil_zone,
};

// ---------------------------------------------------------------------------
// Boost: -15..+10 psi. Vacuum gets a compressed third of the arc (90°) and
// boost gets the rest (180°). The bar grows out from 0 psi in either
// direction: red for vacuum, azure for boost.

pub const BOOST_MIN_PSI: f32 = -15.0;
pub const BOOST_MAX_PSI: f32 = 10.0;

fn boost_zone(spec: &GaugeSpec, start: f32) -> Color {
    if start < spec.anchor - 0.01 { color::RED } else { color::AZURE }
}

static BOOST_TICKS: [Tick; 17] = [
    major(-15.0, "\u{2212}15"),
    minor(-12.5),
    major(-10.0, "\u{2212}10"),
    minor(-7.5),
    major(-5.0, "\u{2212}5"),
    minor(-2.5),
    major(0.0, "0"),
    minor(1.0),
    major(2.0, "2"),
    minor(3.0),
    major(4.0, "4"),
    minor(5.0),
    major(6.0, "6"),
    minor(7.0),
    major(8.0, "8"),
    minor(9.0),
    major(10.0, "10"),
];

pub static BOOST: GaugeSpec = GaugeSpec {
    kind: GaugeKind::Boost,
    indicator: Indicator::Bar,
    scale: Scale {
        points: &[
            (BOOST_MIN_PSI, dial::SWEEP_START_DEG),
            (0.0, dial::SWEEP_START_DEG + 90.0),
            (BOOST_MAX_PSI, dial::SWEEP_END_DEG),
        ],
    },
    anchor: 0.0,
    deadband: 0.15,
    min_lit: 0,
    ticks: &BOOST_TICKS,
    bottom_label: "BOOST",
    units: "PSI",
    readout: ReadoutStyle::Decimal,
    zone_color: boost_zone,
};

// ---------------------------------------------------------------------------
// Tachometer: 0–8000 RPM from the CAN bus, numbered in thousands. The MX-5 ND
// redline is 7500 RPM (6800 on the early 2.0 L), so the bar turns gold from
// 6200 and red from 6800; adjust these for another engine.

pub const TACH_MAX_RPM: f32 = 8000.0;
pub const TACH_SHIFT_RPM: f32 = 6200.0;
pub const TACH_REDLINE_RPM: f32 = 6800.0;

/// Unlike the other gauges, a tach segment takes the color of where it *ends*,
/// so the first segment reaching past the redline is already red: at 6850 RPM
/// the bar shows red, not a gold segment that happens to start at 6667.
fn tach_zone(spec: &GaugeSpec, start: f32) -> Color {
    let end = spec.scale.value(spec.scale.angle(start) + dial::SEG_DEG);
    // Small tolerance so a segment ending exactly on a threshold stays below it.
    let v = end - 0.01;
    if v > TACH_REDLINE_RPM {
        color::RED
    } else if v > TACH_SHIFT_RPM {
        color::GOLD
    } else {
        color::AZURE
    }
}

static TACH_TICKS: [Tick; 17] = [
    major(0.0, "0"),
    minor(500.0),
    major(1000.0, "1"),
    minor(1500.0),
    major(2000.0, "2"),
    minor(2500.0),
    major(3000.0, "3"),
    minor(3500.0),
    major(4000.0, "4"),
    minor(4500.0),
    major(5000.0, "5"),
    minor(5500.0),
    major(6000.0, "6"),
    minor(6500.0),
    major(7000.0, "7"),
    minor(7500.0),
    major(8000.0, "8"),
];

pub static TACH: GaugeSpec = GaugeSpec {
    kind: GaugeKind::Tach,
    indicator: Indicator::Bar,
    scale: Scale { points: &[(0.0, dial::SWEEP_START_DEG), (TACH_MAX_RPM, dial::SWEEP_END_DEG)] },
    anchor: 0.0,
    deadband: 0.0,
    min_lit: 0,
    ticks: &TACH_TICKS,
    bottom_label: "TACH",
    units: "RPM",
    readout: ReadoutStyle::Integer,
    zone_color: tach_zone,
};

// ---------------------------------------------------------------------------
// Coolant temperature: 120–270 °F from the CAN bus. That is 5 °F per segment,
// so every zone threshold falls on a segment boundary, and a warmed-up engine
// (about 195 °F) sits at the top of the arc. Mazda's MX-5 owner's manual says
// coolant stays at or below 100 °C (212 °F) in normal driving and goes past
// that only under heavy load, so the bar is green from 160 °F (warmed up) to
// 220, gold from 220 and red from 240. The thresholds are judgment calls, not
// Mazda's figures; adjust them to taste.

pub const COOLANT_MIN_F: f32 = 120.0;
pub const COOLANT_MAX_F: f32 = 270.0;
pub const COOLANT_OPERATING_F: f32 = 160.0;
pub const COOLANT_CAUTION_F: f32 = 220.0;
pub const COOLANT_DANGER_F: f32 = 240.0;

fn coolant_zone(_: &GaugeSpec, start: f32) -> Color {
    temp_zone(start, COOLANT_OPERATING_F, COOLANT_CAUTION_F, COOLANT_DANGER_F)
}

/// Numbered every 30 °F, with short ticks every 10 °F between.
static COOLANT_TICKS: [Tick; 16] = [
    major(120.0, "120"),
    minor(130.0),
    minor(140.0),
    major(150.0, "150"),
    minor(160.0),
    minor(170.0),
    major(180.0, "180"),
    minor(190.0),
    minor(200.0),
    major(210.0, "210"),
    minor(220.0),
    minor(230.0),
    major(240.0, "240"),
    minor(250.0),
    minor(260.0),
    major(270.0, "270"),
];

pub static COOLANT: GaugeSpec = GaugeSpec {
    kind: GaugeKind::Coolant,
    indicator: Indicator::Bar,
    scale: Scale { points: &[(COOLANT_MIN_F, dial::SWEEP_START_DEG), (COOLANT_MAX_F, dial::SWEEP_END_DEG)] },
    anchor: COOLANT_MIN_F,
    deadband: 0.0,
    // Like oil temp, a cold engine still lights one segment, so a working
    // gauge never looks like a fault.
    min_lit: 1,
    ticks: &COOLANT_TICKS,
    bottom_label: "COOLANT",
    units: "\u{b0}F",
    readout: ReadoutStyle::Integer,
    zone_color: coolant_zone,
};

// ---------------------------------------------------------------------------
// Intake air temperature: 30–180 °F from the CAN bus, read after the
// intercooler. That is 5 °F per segment, so the thresholds, and any multiple
// of 5 they move to, fall on segment boundaries. The bar is azure below 60 °F,
// like the other temperatures while cold, and green from 60. Cold intake air
// does the engine no harm; the azure only marks a cold day. Hot charge air
// makes the engine prone to knock under boost (the 2.0 L runs 13:1
// compression), and the ECU retards timing more the hotter it gets: the bar is
// gold from 135 °F and red from 150 °F, where sustained heat risks knock
// damage. No ND figure was found; these are judgment calls. Adjust them to the
// tune's timing tables.

pub const INTAKE_MIN_F: f32 = 30.0;
pub const INTAKE_MAX_F: f32 = 180.0;
pub const INTAKE_OPERATING_F: f32 = 60.0;
pub const INTAKE_CAUTION_F: f32 = 135.0;
pub const INTAKE_DANGER_F: f32 = 150.0;

fn intake_zone(_: &GaugeSpec, start: f32) -> Color {
    temp_zone(start, INTAKE_OPERATING_F, INTAKE_CAUTION_F, INTAKE_DANGER_F)
}

/// Numbered every 30 °F, with short ticks every 10 °F between.
static INTAKE_TICKS: [Tick; 16] = [
    major(30.0, "30"),
    minor(40.0),
    minor(50.0),
    major(60.0, "60"),
    minor(70.0),
    minor(80.0),
    major(90.0, "90"),
    minor(100.0),
    minor(110.0),
    major(120.0, "120"),
    minor(130.0),
    minor(140.0),
    major(150.0, "150"),
    minor(160.0),
    minor(170.0),
    major(180.0, "180"),
];

pub static INTAKE_TEMP: GaugeSpec = GaugeSpec {
    kind: GaugeKind::IntakeTemp,
    indicator: Indicator::Bar,
    scale: Scale { points: &[(INTAKE_MIN_F, dial::SWEEP_START_DEG), (INTAKE_MAX_F, dial::SWEEP_END_DEG)] },
    anchor: INTAKE_MIN_F,
    deadband: 0.0,
    // Like the other temperatures, a reading below the scale still lights one
    // segment, so a working gauge never looks like a fault.
    min_lit: 1,
    ticks: &INTAKE_TICKS,
    bottom_label: "INTAKE AIR",
    units: "\u{b0}F",
    readout: ReadoutStyle::Integer,
    zone_color: intake_zone,
};

// ---------------------------------------------------------------------------
// Mixture: 10–20 AFR (gasoline-equivalent), the engine computer's front
// wideband sensor, polled over the car's bus by the hub. A single marker
// segment shows where the mixture is, not a bar: what matters is where it sits
// between rich and lean, not how far it has come from the bottom. That is 1/3
// AFR per segment, so every threshold falls on a segment boundary. The marker
// is azure below 11 (rich, past what an engine makes power at), green from 11
// to 13 (power), white from 13 to 16 (cruise, with stoichiometric 14.7 in the
// middle) and gold from 16 (lean). There is no red zone: fuel cut on every lift
// reads far past the top of the scale, and it is the lean reading seen most,
// so red would flash on every shift. The lean warning for a mixture that is
// lean under boost is a separate alert.

pub const MIXTURE_MIN_AFR: f32 = 10.0;
pub const MIXTURE_MAX_AFR: f32 = 20.0;
pub const MIXTURE_POWER_AFR: f32 = 11.0;
pub const MIXTURE_CRUISE_AFR: f32 = 13.0;
pub const MIXTURE_LEAN_AFR: f32 = 16.0;

fn mixture_zone(_: &GaugeSpec, start: f32) -> Color {
    // Small tolerance so a segment starting exactly on a threshold counts as in it.
    let v = start + 0.01;
    if v >= MIXTURE_LEAN_AFR {
        color::GOLD
    } else if v >= MIXTURE_CRUISE_AFR {
        color::WHITE
    } else if v >= MIXTURE_POWER_AFR {
        color::GREEN
    } else {
        color::AZURE
    }
}

/// Numbered every 2 AFR, with short ticks on the odd ones between.
static MIXTURE_TICKS: [Tick; 11] = [
    major(10.0, "10"),
    minor(11.0),
    major(12.0, "12"),
    minor(13.0),
    major(14.0, "14"),
    minor(15.0),
    major(16.0, "16"),
    minor(17.0),
    major(18.0, "18"),
    minor(19.0),
    major(20.0, "20"),
];

pub static MIXTURE: GaugeSpec = GaugeSpec {
    kind: GaugeKind::Mixture,
    indicator: Indicator::Marker,
    scale: Scale { points: &[(MIXTURE_MIN_AFR, dial::SWEEP_START_DEG), (MIXTURE_MAX_AFR, dial::SWEEP_END_DEG)] },
    anchor: MIXTURE_MIN_AFR,
    deadband: 0.0,
    min_lit: 0,
    ticks: &MIXTURE_TICKS,
    bottom_label: "MIXTURE",
    units: "AFR",
    readout: ReadoutStyle::Decimal,
    zone_color: mixture_zone,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixture_marker_lights_one_segment() {
        let s = &MIXTURE;
        assert_eq!(s.lit(None), (0, 0));
        assert_eq!(s.lit(Some(9.0)), (0, 1)); // below the scale: parked on the first
        assert_eq!(s.lit(Some(10.0)), (0, 1));
        assert_eq!(s.lit(Some(11.0)), (3, 4)); // a whole AFR starts a segment
        assert_eq!(s.lit(Some(13.0)), (9, 10));
        assert_eq!(s.lit(Some(14.7)), (14, 15));
        assert_eq!(s.lit(Some(15.0)), (15, 16));
        assert_eq!(s.lit(Some(20.0)), (29, 30));
        assert_eq!(s.lit(Some(29.4)), (29, 30)); // fuel cut
    }

    #[test]
    fn mixture_zones_fall_on_segment_boundaries() {
        let s = &MIXTURE;
        // 10 AFR over 30 segments: segment i starts at 10 + i/3.
        assert_eq!(s.segment_color(2), color::AZURE); // 10.67
        assert_eq!(s.segment_color(3), color::GREEN); // 11
        assert_eq!(s.segment_color(8), color::GREEN); // 12.67
        assert_eq!(s.segment_color(9), color::WHITE); // 13
        assert_eq!(s.segment_color(17), color::WHITE); // 15.67
        assert_eq!(s.segment_color(18), color::GOLD); // 16
        assert_eq!(s.segment_color(29), color::GOLD);
    }

    #[test]
    fn mixture_reads_out_in_tenths() {
        let r = MIXTURE.format(Some(14.7));
        assert_eq!((r.major.as_str(), r.minor.as_deref()), ("14", Some(".7")));
        let r = MIXTURE.format(Some(29.4));
        assert_eq!((r.major.as_str(), r.minor.as_deref()), ("29", Some(".4")));
        assert_eq!((MIXTURE.bottom_label, MIXTURE.units), ("MIXTURE", "AFR"));
        assert_eq!((GaugeKind::Mixture.to_u8(), GaugeKind::from_u8(6)), (6, Some(GaugeKind::Mixture)));
    }

    #[test]
    fn oil_zones_change_at_thresholds() {
        let s = &OIL_TEMP;
        // 200 °F over 30 segments: segment i starts at 120 + 6.67·i.
        assert_eq!(s.segment_color(0), color::AZURE);
        assert_eq!(s.segment_color(5), color::AZURE); // 153.3
        assert_eq!(s.segment_color(6), color::GREEN); // 160.0
        assert_eq!(s.segment_color(20), color::GREEN); // 253.3
        assert_eq!(s.segment_color(21), color::GOLD); // 260.0
        assert_eq!(s.segment_color(24), color::GOLD); // 280.0
        assert_eq!(s.segment_color(25), color::RED); // 286.7
        assert_eq!(s.segment_color(29), color::RED);
    }

    #[test]
    fn boost_zones_split_at_zero() {
        assert_eq!(BOOST.segment_color(9), color::RED);
        assert_eq!(BOOST.segment_color(10), color::AZURE);
    }

    #[test]
    fn oil_lit_ranges() {
        let s = &OIL_TEMP;
        assert_eq!(s.lit(None), (0, 0));
        assert_eq!(s.lit(Some(60.0)), (0, 1)); // cold: still one segment, unlike no reading
        assert_eq!(s.lit(Some(120.0)), (0, 1));
        assert_eq!(s.lit(Some(320.0)), (0, 30));
        assert_eq!(s.lit(Some(400.0)), (0, 30));
        assert_eq!(s.lit(Some(220.0)), (0, 15));
    }

    #[test]
    fn boost_lit_ranges_and_deadband() {
        let s = &BOOST;
        assert_eq!(s.lit(Some(0.1)), (10, 10));
        assert_eq!(s.lit(Some(-0.1)), (10, 10));
        assert_eq!(s.lit(Some(0.3)), (10, 11));
        assert_eq!(s.lit(Some(-15.0)), (0, 10));
        assert_eq!(s.lit(Some(10.0)), (10, 30));
        assert_eq!(s.lit(Some(-1.6)), (8, 10)); // 1.5 psi per vacuum segment
        assert_eq!(s.lit(Some(29.9)), (10, 30)); // past the top: CAN allows about +29.9 psi
    }

    #[test]
    fn tach_zones_and_lit_ranges() {
        // 8000 RPM over 30 segments: segment i starts at 266.7·i.
        assert_eq!(TACH.segment_color(0), color::AZURE);
        // Each segment is colored by where it ends.
        assert_eq!(TACH.segment_color(22), color::AZURE); // 5867–6133
        assert_eq!(TACH.segment_color(23), color::GOLD); // 6133–6400, reaches past 6200
        assert_eq!(TACH.segment_color(24), color::GOLD); // 6400–6667
        assert_eq!(TACH.segment_color(25), color::RED); // 6667–6933, reaches past 6800
        // At 6850 RPM, just past the redline, the last lit segment is red.
        let (_, end) = TACH.lit(Some(6850.0));
        assert_eq!(TACH.segment_color(end - 1), color::RED);
        assert_eq!(TACH.segment_color(29), color::RED);
        assert_eq!(TACH.lit(Some(0.0)), (0, 0));
        assert_eq!(TACH.lit(Some(4000.0)), (0, 15));
        assert_eq!(TACH.lit(Some(9000.0)), (0, 30));
        assert_eq!(TACH.format(Some(3456.4)).major, "3456");
    }

    #[test]
    fn coolant_zones_fall_on_segment_boundaries() {
        let s = &COOLANT;
        // 150 °F over 30 segments: segment i starts at 120 + 5·i.
        assert_eq!(s.segment_color(0), color::AZURE);
        assert_eq!(s.segment_color(7), color::AZURE); // 155
        assert_eq!(s.segment_color(8), color::GREEN); // 160
        assert_eq!(s.segment_color(19), color::GREEN); // 215
        assert_eq!(s.segment_color(20), color::GOLD); // 220
        assert_eq!(s.segment_color(23), color::GOLD); // 235
        assert_eq!(s.segment_color(24), color::RED); // 240
        assert_eq!(s.segment_color(29), color::RED);
        // So the bar always ends in the color of the zone the reading is in.
        for (v, c) in [
            (159.0, color::AZURE),
            (161.0, color::GREEN),
            (219.0, color::GREEN),
            (221.0, color::GOLD),
            (239.0, color::GOLD),
            (241.0, color::RED),
        ] {
            let (_, end) = s.lit(Some(v));
            assert_eq!(s.segment_color(end - 1), c, "{v} \u{b0}F");
        }
    }

    #[test]
    fn intake_zones_fall_on_segment_boundaries() {
        let s = &INTAKE_TEMP;
        // 150 °F over 30 segments: segment i starts at 30 + 5·i.
        assert_eq!(s.segment_color(0), color::AZURE);
        assert_eq!(s.segment_color(5), color::AZURE); // 55
        assert_eq!(s.segment_color(6), color::GREEN); // 60
        assert_eq!(s.segment_color(20), color::GREEN); // 130
        assert_eq!(s.segment_color(21), color::GOLD); // 135
        assert_eq!(s.segment_color(23), color::GOLD); // 145
        assert_eq!(s.segment_color(24), color::RED); // 150
        assert_eq!(s.segment_color(29), color::RED);
        for (v, c) in [
            (59.0, color::AZURE),
            (61.0, color::GREEN),
            (134.0, color::GREEN),
            (136.0, color::GOLD),
            (149.0, color::GOLD),
            (151.0, color::RED),
        ] {
            let (_, end) = s.lit(Some(v));
            assert_eq!(s.segment_color(end - 1), c, "{v} \u{b0}F");
        }
    }

    #[test]
    fn intake_lit_ranges() {
        let s = &INTAKE_TEMP;
        assert_eq!(s.lit(None), (0, 0));
        assert_eq!(s.lit(Some(-10.0)), (0, 1)); // a winter start: one segment
        assert_eq!(s.lit(Some(30.0)), (0, 1));
        assert_eq!(s.lit(Some(105.0)), (0, 15));
        assert_eq!(s.lit(Some(180.0)), (0, 30));
        assert_eq!(s.lit(Some(300.0)), (0, 30));
    }

    #[test]
    fn coolant_lit_ranges() {
        let s = &COOLANT;
        assert_eq!(s.lit(None), (0, 0));
        assert_eq!(s.lit(Some(20.0)), (0, 1)); // a cold winter start: one segment
        assert_eq!(s.lit(Some(120.0)), (0, 1));
        assert_eq!(s.lit(Some(195.0)), (0, 15)); // warmed up: half the arc
        assert_eq!(s.lit(Some(270.0)), (0, 30));
        assert_eq!(s.lit(Some(400.0)), (0, 30));
        assert_eq!(s.format(Some(194.4)).major, "194");
    }

    #[test]
    fn readout_formatting() {
        assert_eq!(OIL_TEMP.format(Some(167.4)).major, "167");
        assert_eq!(OIL_TEMP.format(None).major, NO_READING);
        assert_eq!(OIL_TEMP.format(Some(f32::NAN)).major, NO_READING);
        let r = BOOST.format(Some(-12.36));
        assert_eq!((r.major.as_str(), r.minor.as_deref()), ("\u{2212}12", Some(".4")));
        let r = BOOST.format(Some(-0.04));
        assert_eq!((r.major.as_str(), r.minor.as_deref()), ("0", Some(".0")));
        let r = BOOST.format(Some(-0.06));
        assert_eq!((r.major.as_str(), r.minor.as_deref()), ("\u{2212}0", Some(".1")));
        let r = BOOST.format(Some(9.96));
        assert_eq!((r.major.as_str(), r.minor.as_deref()), ("10", Some(".0")));
    }

    #[test]
    fn kind_codes_round_trip() {
        for k in GaugeKind::ALL {
            assert_eq!(GaugeKind::from_u8(k.to_u8()), Some(k));
        }
        assert_eq!(GaugeKind::from_u8(0xFF), None);
    }
}
