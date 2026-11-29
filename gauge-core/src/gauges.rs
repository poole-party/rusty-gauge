//! The two gauges: ranges, scales, tick marks, labels, zone colors and readout
//! formatting. Ranges and zone thresholds come from the MicroPython gauge.

use alloc::format;
use alloc::string::String;

use crate::color::{self, Color};
use crate::dial::{self, Scale};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GaugeKind {
    OilTemp,
    Boost,
}

impl GaugeKind {
    pub fn spec(self) -> &'static GaugeSpec {
        match self {
            GaugeKind::OilTemp => &OIL_TEMP,
            GaugeKind::Boost => &BOOST,
        }
    }

    /// Stable code for persisting the selection.
    pub fn to_u8(self) -> u8 {
        match self {
            GaugeKind::OilTemp => 1,
            GaugeKind::Boost => 2,
        }
    }

    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(GaugeKind::OilTemp),
            2 => Some(GaugeKind::Boost),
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

pub struct GaugeSpec {
    pub kind: GaugeKind,
    pub scale: Scale,
    /// Value the bar grows from (the bottom of the range, or 0 psi for boost).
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
// Oil temperature: 120–320 °F, zone colors from `temp_gauge.py`.

pub const OIL_MIN_F: f32 = 120.0;
pub const OIL_MAX_F: f32 = 320.0;
pub const OIL_OPERATING_F: f32 = 160.0;
pub const OIL_CAUTION_F: f32 = 260.0;
pub const OIL_DANGER_F: f32 = 285.0;

fn oil_zone(_: &GaugeSpec, start: f32) -> Color {
    // Small tolerance so a segment starting exactly on a threshold counts as in it.
    let v = start + 0.01;
    if v >= OIL_DANGER_F {
        color::RED
    } else if v >= OIL_CAUTION_F {
        color::GOLD
    } else if v >= OIL_OPERATING_F {
        color::GREEN
    } else {
        color::AZURE
    }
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
    scale: Scale { points: &[(OIL_MIN_F, dial::SWEEP_START_DEG), (OIL_MAX_F, dial::SWEEP_END_DEG)] },
    anchor: OIL_MIN_F,
    deadband: 0.0,
    min_lit: 1,
    ticks: &OIL_TICKS,
    bottom_label: "OIL TEMP",
    units: "\u{b0}F",
    readout: ReadoutStyle::Integer,
    zone_color: oil_zone,
};

// ---------------------------------------------------------------------------
// Boost: -15..+10 psi. Like the MicroPython gauge, vacuum gets a compressed
// third of the arc (90°) and boost gets the rest (180°). The bar grows out from
// 0 psi in either direction: red for vacuum, azure for boost.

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oil_zones_follow_pico_thresholds() {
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
        assert_eq!(s.lit(Some(60.0)), (0, 1)); // cold: one segment, like the Pico gauge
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
        for k in [GaugeKind::OilTemp, GaugeKind::Boost] {
            assert_eq!(GaugeKind::from_u8(k.to_u8()), Some(k));
        }
        assert_eq!(GaugeKind::from_u8(0xFF), None);
    }
}
