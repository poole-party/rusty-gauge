//! The shift light: where it shows (SHIFT SHOW on the main menu), and what.
//!
//! Six dots sit in the gap at the bottom of the dial. As the RPM climbs to the
//! shift point they light green in pairs, from the outside in, as a countdown.
//! Past the shift point all six flash gold, and past the redline red, so it
//! catches the eye. Every threshold has a little hysteresis, so an engine held
//! right at one doesn't make the dots chatter.

use crate::color::{self, Color};
use crate::gauges::{GaugeKind, TACH_REDLINE_RPM, TACH_SHIFT_RPM};

/// Which gauges show the shift light: SHIFT SHOW's value on the main menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShiftShow {
    /// Behind every gauge.
    AllGauges,
    /// Only while the tach is on screen.
    #[default]
    TachOnly,
    /// Never.
    Off,
}

impl ShiftShow {
    /// In the order a tap on the menu value cycles through them.
    pub const ALL: [ShiftShow; 3] = [ShiftShow::AllGauges, ShiftShow::TachOnly, ShiftShow::Off];

    /// The value after this one when SHIFT SHOW's value is tapped.
    pub fn next(self) -> ShiftShow {
        match self {
            ShiftShow::AllGauges => ShiftShow::TachOnly,
            ShiftShow::TachOnly => ShiftShow::Off,
            ShiftShow::Off => ShiftShow::AllGauges,
        }
    }

    /// Stable code for persisting the choice. Never renumber these.
    pub fn to_u8(self) -> u8 {
        match self {
            ShiftShow::AllGauges => 1,
            ShiftShow::TachOnly => 2,
            ShiftShow::Off => 3,
        }
    }

    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(ShiftShow::AllGauges),
            2 => Some(ShiftShow::TachOnly),
            3 => Some(ShiftShow::Off),
            _ => None,
        }
    }

    /// Whether the shift light shows while `kind` is on screen.
    pub fn shows_on(self, kind: GaugeKind) -> bool {
        match self {
            ShiftShow::AllGauges => true,
            ShiftShow::TachOnly => kind == GaugeKind::Tach,
            ShiftShow::Off => false,
        }
    }
}

/// How many dots there are.
pub const DOTS: usize = 6;
/// The RPM at which each pair of dots lights green, the outermost pair first.
pub const COUNTDOWN_RPM: [f32; 3] = [5000.0, 5400.0, 5800.0];
/// How far below where it came on each threshold goes off again: a lit pair,
/// the flash, and red.
pub const HYSTERESIS_RPM: f32 = 100.0;
/// An unlit dot: the grey of the unlit track.
pub const DIM: Color = color::TRACK_GREY;

/// The flash goes off below this, once on from [`TACH_SHIFT_RPM`].
pub const SHIFT_OFF_RPM: f32 = TACH_SHIFT_RPM - HYSTERESIS_RPM;
/// Red goes back to gold below this, once red from [`TACH_REDLINE_RPM`].
pub const REDLINE_OFF_RPM: f32 = TACH_REDLINE_RPM - HYSTERESIS_RPM;
/// The flash is on this long, then off this long: 4 Hz. Flashes faster than
/// 3 Hz can trigger seizures in people sensitive to them when they cover a
/// large part of the view (WCAG's general flash threshold); six small dots are
/// far below that. Keep it so if the dots grow.
pub const FLASH_HALF_MS: u64 = 125;

/// Where the RPM is: past the shift point, or past the redline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Zone {
    Shift,
    Over,
}

impl Zone {
    /// The dots' color in this zone, matching the tach bar's.
    fn color(self) -> Color {
        match self {
            Zone::Shift => color::GOLD,
            Zone::Over => color::RED,
        }
    }
}

/// The shift light's state, updated with the RPM every frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShiftLight {
    zone: Option<Zone>,
    /// How many pairs of dots the countdown lights, from the outside in.
    pairs: usize,
    /// When the current zone run started, from no zone. The flash keeps its
    /// rhythm through a change between gold and red.
    on_since_ms: u64,
}

impl ShiftLight {
    /// Takes in the RPM at `now_ms`; `None` (no reading) puts every dot out.
    pub fn update(&mut self, rpm: Option<f32>, now_ms: u64) {
        let Some(rpm) = rpm else {
            self.zone = None;
            self.pairs = 0;
            return;
        };
        // The thresholds rise, so the lit pairs are always the outermost ones.
        let lit = |(k, &on): (usize, &f32)| rpm >= on || (k < self.pairs && rpm >= on - HYSTERESIS_RPM);
        self.pairs = COUNTDOWN_RPM.iter().enumerate().filter(|&p| lit(p)).count();
        self.zone = match self.zone {
            None if rpm >= TACH_SHIFT_RPM => {
                self.on_since_ms = now_ms;
                Some(if rpm >= TACH_REDLINE_RPM { Zone::Over } else { Zone::Shift })
            }
            None => None,
            Some(_) if rpm < SHIFT_OFF_RPM => None,
            Some(Zone::Shift) if rpm >= TACH_REDLINE_RPM => Some(Zone::Over),
            Some(Zone::Over) if rpm < REDLINE_OFF_RPM => Some(Zone::Shift),
            zone => zone,
        };
    }

    /// Each dot's color at `now_ms`, left to right: in a zone all of them
    /// flash its color (dim on the off half), otherwise the countdown's pairs
    /// are green.
    pub fn dots(&self, now_ms: u64) -> [Color; DOTS] {
        if let Some(zone) = self.zone {
            let on = (now_ms.saturating_sub(self.on_since_ms) / FLASH_HALF_MS).is_multiple_of(2);
            return [if on { zone.color() } else { DIM }; DOTS];
        }
        let mut dots = [DIM; DOTS];
        for k in 0..self.pairs {
            dots[k] = color::GREEN;
            dots[DOTS - 1 - k] = color::GREEN;
        }
        dots
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_hysteresis() {
        use Zone::*;
        let mut s = ShiftLight::default();
        let steps = [
            (Some(6199.0), None),
            (Some(6200.0), Some(Shift)),
            (Some(6150.0), Some(Shift)),
            (Some(6099.0), None),
            (Some(6800.0), Some(Over)),
            (Some(6750.0), Some(Over)),
            (Some(6699.0), Some(Shift)),
            (Some(6800.0), Some(Over)),
            (Some(6100.0), Some(Shift)),
            (Some(6900.0), Some(Over)),
            (None, None),
            (Some(6250.0), Some(Shift)),
        ];
        for (i, (rpm, zone)) in steps.into_iter().enumerate() {
            s.update(rpm, i as u64 * 10);
            assert_eq!(s.zone, zone, "step {i}: {rpm:?}");
        }
    }

    #[test]
    fn countdown_lights_pairs_from_the_outside_in() {
        let (o, g) = (DIM, color::GREEN);
        let mut s = ShiftLight::default();
        let steps = [
            (Some(4999.0), [o, o, o, o, o, o]),
            (Some(5000.0), [g, o, o, o, o, g]),
            (Some(5400.0), [g, g, o, o, g, g]),
            (Some(5800.0), [g, g, g, g, g, g]),
            // Each pair goes out 100 RPM below where it lit.
            (Some(5701.0), [g, g, g, g, g, g]),
            (Some(5699.0), [g, g, o, o, g, g]),
            (Some(5750.0), [g, g, o, o, g, g]),
            (Some(4950.0), [g, o, o, o, o, g]),
            (Some(4899.0), [o, o, o, o, o, o]),
            (Some(6150.0), [g, g, g, g, g, g]),
            (None, [o, o, o, o, o, o]),
        ];
        for (i, (rpm, dots)) in steps.into_iter().enumerate() {
            s.update(rpm, i as u64 * 10);
            assert_eq!(s.dots(i as u64 * 10), dots, "step {i}: {rpm:?}");
        }
    }

    /// In a zone every dot flashes its color, starting on, and goes dim (not
    /// green) on the flash's off half. The rhythm carries on through a change
    /// between gold and red, and starts over, on, when the flash comes back.
    #[test]
    fn in_a_zone_every_dot_flashes() {
        let (gold, red, dim) = ([color::GOLD; DOTS], [color::RED; DOTS], [DIM; DOTS]);
        let mut s = ShiftLight::default();
        s.update(Some(6200.0), 1000);
        assert_eq!([s.dots(1000), s.dots(1124), s.dots(1125), s.dots(1249), s.dots(1250)], [gold, gold, dim, dim, gold]);
        // Into the red mid-flash: same rhythm, new color.
        s.update(Some(6800.0), 1200);
        assert_eq!([s.dots(1200), s.dots(1250)], [dim, red]);
        // Back under the shift point, but still past the countdown: green.
        s.update(Some(6000.0), 1400);
        assert_eq!(s.dots(1400), [color::GREEN; DOTS]);
        // Back in, on what the old rhythm would make an off half: on.
        s.update(Some(6300.0), 2130);
        assert_eq!(s.dots(2130), gold);
    }
}
