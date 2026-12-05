//! Decoding the engine data the gauge reads off the car's CAN bus.
//!
//! The IDs and scaling are for the Mazda MX-5 ND high-speed CAN bus (500 kbit/s,
//! OBD-II pins 6 = CAN-H and 14 = CAN-L). All multi-byte values are big-endian.
//! Sources, referred to below by the names in quotes:
//! - "the sheet": the RaceCapture MX-5 CAN mapping sheet linked from
//!   <https://mx5things.blog/2017/02/18/can-bus-sniffer/>;
//! - "the Mazda 6 comment": a reader's comment on that post decoding a 2017
//!   Mazda 6 SkyActiv diesel;
//! - "the ND DBC": `MX5ND_6thGenMazda_HSCAN.dbc` from
//!   <https://github.com/berumiya/CAN_DBC_6thGenMazda>, decoded from 2015–2023
//!   MX-5s (ND1 and ND2). Its author decoded the pressures on a bench ECU,
//!   comparing each frame with the ECU's own reading in FORScan: MAP in issue
//!   #8, barometric pressure in issue #22;
//! - "the ND1 DBC": `MAZDA_MX-5_2015_1.5L_MT_JP.dbc` from
//!   <https://github.com/takakka/CAN_DBC_MAZDA_MX-5_2015>, the ND DBC adapted
//!   by comparing its signals with logs from a 2015 Japanese MX-5 (1.5 L, six-speed
//!   manual);
//! - "the ND2 repo": <https://github.com/gitgc/mx5-miata-nd2-obd-can>, logged
//!   on 2020–2021 US ND2s (2.0 L) and checked against OBD-II PIDs;
//! - "opendbc": comma.ai's `mazda_2017.dbc` (<https://github.com/commaai/opendbc>)
//!   for the CX-5, CX-9, Mazda 3 and Mazda 6, which share the MX-5's
//!   electrical architecture.

use crate::sensor::c_to_f;

/// The bus bitrate, in bits per second.
pub const BITRATE: u32 = 500_000;

// ---------------------------------------------------------------------------
// Engine RPM: 0x202, bytes 0–1. The ND DBC scales it by exactly 1/4, and the
// Mazda 6 comment says "Engine RPM x4", the usual Mazda encoding. The sheet
// gives 707/2850 (≈ 0.248), within 0.8 %. If the readout disagrees with the
// car's own tachometer, `RPM_PER_COUNT` is the number to adjust.

/// The frame carrying engine RPM (it also carries vehicle speed and throttle).
pub const RPM_ID: u16 = 0x202;
pub const RPM_PER_COUNT: f32 = 0.25;
/// Raw values above this mean the field isn't valid (Mazda fills invalid
/// fields with 0xFFFF). 12 000 RPM is far past any MX-5 engine's limit.
pub const RPM_MAX_VALID: f32 = 12_000.0;

/// With no RPM frame for this long, the reading is treated as lost. The ECU
/// sends 0x202 many times a second while the ignition is on.
pub const RPM_TIMEOUT_MS: u64 = 500;

/// Engine RPM from a frame, if `id` is the RPM frame and its data is valid.
pub fn decode_rpm(id: u16, data: &[u8]) -> Option<f32> {
    if id != RPM_ID {
        return None;
    }
    let &[hi, lo, ..] = data else { return None };
    let rpm = u16::from_be_bytes([hi, lo]) as f32 * RPM_PER_COUNT;
    (rpm <= RPM_MAX_VALID).then_some(rpm)
}

// ---------------------------------------------------------------------------
// Engine coolant temperature: 0x420, byte 0, in whole °C offset by 40 (raw 0
// is −40 °C), the same encoding as the standard OBD-II coolant PID. The sheet
// and the ND DBC both give byte 0, unsigned, factor 1, offset −40 °C; opendbc
// also has the coolant temperature in byte 0. The Mazda 6 comment agrees on
// the byte but gives "Deg C +30", which no MX-5 source does. If the readout
// is off from a scan tool's coolant reading by 10 °C (18 °F),
// `COOLANT_OFFSET_C` is the number to check.

/// The frame carrying engine coolant temperature (it also carries the outside
/// air temperature and some warning lights).
pub const COOLANT_ID: u16 = 0x420;
pub const COOLANT_OFFSET_C: f32 = -40.0;
/// Mazda's fill for a field that isn't valid. As a reading it would be
/// 215 °C. Every other value is shown, even off the top of the scale, so a
/// real overheat is never hidden.
pub const COOLANT_INVALID: u8 = 0xFF;

/// With no coolant frame for this long, the reading is treated as lost. None
/// of the sources give 0x420's period; coolant temperature changes slowly, so
/// a generous timeout costs nothing.
pub const COOLANT_TIMEOUT_MS: u64 = 2000;

/// Engine coolant temperature in °F from a frame, if `id` is the coolant frame
/// and its data is valid.
pub fn decode_coolant_f(id: u16, data: &[u8]) -> Option<f32> {
    if id != COOLANT_ID {
        return None;
    }
    let &[raw, ..] = data else { return None };
    (raw != COOLANT_INVALID).then(|| c_to_f(raw as f32 + COOLANT_OFFSET_C))
}

// ---------------------------------------------------------------------------
// Manifold absolute pressure: 0x0FD, byte 6, whole kPa offset by 2. The ND DBC
// gives byte 6, factor 1, offset +2 kPa: on the bench, raw 0x61 (97) went out
// while FORScan read 99.0 kPa. The ND2 repo agrees on the byte but gives no
// offset (checked against OBD PID 0x0B); opendbc has the same byte of 0x0FD,
// unscaled, as `GAS_CMD`. The DBC's 10–115 kPa range is the stock sensor's; a
// 3-bar sensor with a matching tune reads past it, and the byte carries up to
// 256 kPa (about +22 psi at sea level). With the key on and the engine off the
// manifold is at atmosphere, so MAP should match barometric pressure. If MAP
// reads about 2 kPa above it (boost about +0.3 psi), the offset is really 0:
// `MAP_OFFSET_KPA` is the number to check.

/// The frame carrying manifold absolute pressure (it also carries the manual
/// gearbox's gear: see [`decode_gear_number`]).
pub const MAP_ID: u16 = 0x0FD;
pub const MAP_OFFSET_KPA: f32 = 2.0;
/// Mazda's fill for a field that isn't valid, as with the sensor unplugged.
pub const MAP_INVALID: u8 = 0xFF;

/// With no MAP frame for this long, the reading is treated as lost. The ECU
/// sends 0x0FD every 20 ms.
pub const MAP_TIMEOUT_MS: u64 = 500;

/// Manifold absolute pressure in kPa from a frame, if `id` is the MAP frame and
/// its data is valid.
pub fn decode_map_kpa(id: u16, data: &[u8]) -> Option<f32> {
    if id != MAP_ID {
        return None;
    }
    let &[_, _, _, _, _, _, raw, ..] = data else { return None };
    (raw != MAP_INVALID).then(|| raw as f32 + MAP_OFFSET_KPA)
}

// ---------------------------------------------------------------------------
// The manual gearbox's gear, from two frames.
//
// The gear itself: 0x0FD (the MAP frame), byte 2, bits 3–1, the engine
// computer's own gear number, 1–6. The ND DBC's author saw it follow every
// gear, 6th included, on a 2022 Japanese ND2 on the road (its issue #15), and
// the ND1 DBC confirms it on a 2015 Japanese ND1: "Actual forward gear 1..6;
// updates may lag a shift". Neither says what 0 and 7 mean, and one other
// contributor saw no 6th in it on their car. The high nibble is a counter
// (opendbc's `CTR`), and bit 0 is something else.
//
// Neutral and reverse: 0x165. Byte 4, bits 4–3, is 1 in gear and 2 in neutral
// (the ND DBC's `MT_Gear_Select`, kept by the ND1 DBC; a contributor to the ND
// DBC saw byte 4 = 0x10 in neutral, in its PR #32). Reverse is byte 3, bits 0
// and 1, per the ND1 DBC, which saw both set in reverse. Both DBCs also make all
// of byte 3 a cruise-control field with 1 = on, so bit 0 alone isn't reverse:
// both bits must be set, or cruise control would show `R`. PR #32 instead saw
// byte 4 = 0xC8 in reverse, its bits 7–6 (`MT_Reverse_Select`, 3 = applied);
// that is decoded only for the log, so the car can settle which one is right.
//
// Two more 0x165 fields are decoded only for the serial log, to check on the
// car: byte 2, which the sheet gives as 22 in neutral, 25 with the clutch in
// and 23 with it out; and bytes 6–7, a ratio of engine speed to road speed
// that the ND2 repo buckets into gears (above 4000 → 1st or neutral, 2500 →
// 2nd, 1800 → 3rd, 1400 → 4th, 1100 → 5th, 800 → 6th). The sheet's byte 6
// alone reads 19, 11, 7, 6 and 5 for 1st to 5th. If 0x0FD's gear doesn't work
// on this car, the ratio is the fallback.

/// The frame carrying the neutral and reverse flags (and the gear ratio).
pub const SHIFT_ID: u16 = 0x165;

/// With no gear frame (0x0FD or 0x165) for this long, its part of the gear is
/// treated as lost. The ECU sends 0x0FD every 20 ms and 0x165 every 10 ms.
pub const GEAR_TIMEOUT_MS: u64 = 500;

/// The raw gear number from 0x0FD, 0–7 (1–6 are gears; 0 and 7 are
/// undocumented), if `id` is that frame and it is long enough.
pub fn decode_gear_number(id: u16, data: &[u8]) -> Option<u8> {
    if id != MAP_ID {
        return None;
    }
    let &[_, _, b2, ..] = data else { return None };
    Some((b2 >> 1) & 0x07)
}

/// The fields of 0x165 the gear readout uses or logs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShiftStatus {
    /// Byte 2: neutral 22, clutch in 25, clutch out 23 (per the sheet).
    pub clutch: u8,
    /// Byte 3, bits 1–0: both set in reverse (bit 0 alone is cruise control).
    pub reverse_bits: u8,
    /// Byte 4, bits 4–3: 1 in gear, 2 in neutral.
    pub select: u8,
    /// Byte 4, bits 7–6: 3 with reverse applied, per PR #32. Logged only.
    pub reverse_select: u8,
    /// Bytes 6–7: engine speed over road speed, higher in lower gears.
    pub ratio: u16,
}

impl ShiftStatus {
    pub fn neutral(&self) -> bool {
        self.select == 2
    }

    pub fn reverse(&self) -> bool {
        self.reverse_bits == 0b11
    }
}

/// The neutral and reverse flags (and logged fields) from a frame, if `id` is
/// 0x165 and the frame is complete.
pub fn decode_shift_status(id: u16, data: &[u8]) -> Option<ShiftStatus> {
    if id != SHIFT_ID {
        return None;
    }
    let &[_, _, b2, b3, b4, _, b6, b7, ..] = data else { return None };
    Some(ShiftStatus {
        clutch: b2,
        reverse_bits: b3 & 0x03,
        select: (b4 >> 3) & 0x03,
        reverse_select: (b4 >> 6) & 0x03,
        ratio: u16::from_be_bytes([b6, b7]),
    })
}

// ---------------------------------------------------------------------------
// Barometric pressure: 0x166, 12 bits (the low nibble of byte 4, then byte 5),
// 0.1 kPa per count offset by −267 kPa. Only the ND DBC has it: its author
// pulled a bench 1.5 L ECU's internal sensor down to 85 kPa with a vacuum
// cleaner, and in its screenshot `0E 65` decodes to 101.5 kPa where FORScan
// read 101.0. The sensor is inside the ECU, so it reads the air around it,
// whatever the turbo does. No value is marked invalid, so anything outside a
// plausible range counts as invalid.

/// The frame carrying barometric pressure (it also carries the brake booster's
/// vacuum).
pub const BARO_ID: u16 = 0x166;
/// Barometric pressure outside this range (kPa) isn't a real reading: from
/// about 5.5 km of altitude (Pikes Peak's summit, at 4.3 km, is about 59.5 kPa)
/// to past the highest sea-level pressure recorded (about 108.5 kPa).
pub const BARO_VALID_KPA: core::ops::RangeInclusive<f32> = 50.0..=110.0;

/// With no barometric frame for this long, the reading is treated as lost. The
/// ECU sends 0x166 about every 50 ms; the pressure changes slowly.
pub const BARO_TIMEOUT_MS: u64 = 2000;

/// Barometric pressure in kPa from a frame, if `id` is the barometric frame and
/// its value is plausible.
pub fn decode_baro_kpa(id: u16, data: &[u8]) -> Option<f32> {
    if id != BARO_ID {
        return None;
    }
    let &[_, _, _, _, hi, lo, ..] = data else { return None };
    let raw = ((hi & 0x0F) as i32) << 8 | lo as i32;
    // raw × 0.1 − 267, subtracted in tenths so the range's ends are exact.
    let kpa = (raw - 2670) as f32 / 10.0;
    BARO_VALID_KPA.contains(&kpa).then_some(kpa)
}

// ---------------------------------------------------------------------------
// Boost: manifold pressure above (or, as vacuum, below) the air outside.

pub const PSI_PER_KPA: f32 = 0.145_037_7;

/// Boost in psi from manifold absolute pressure and barometric pressure, both
/// in kPa.
pub fn boost_psi(map_kpa: f32, baro_kpa: f32) -> f32 {
    (map_kpa - baro_kpa) * PSI_PER_KPA
}

// ---------------------------------------------------------------------------
// The controller's hardware filter. Its dual filter has two parts, each
// matching an ID against a code under a mask, so each part takes a pair of the
// frames above.

/// The frames the gauge decodes, in the pairs the two filter parts pass.
pub const FILTER_PAIRS: [(u16, u16); 2] = [(RPM_ID, COOLANT_ID), (MAP_ID, BARO_ID)];

/// A filter code and mask (a set mask bit must match the code) that pass the
/// 11-bit IDs `a` and `b`. They also pass any ID that differs from `a` only in
/// bits where `a` and `b` differ; the decoders drop those frames.
pub const fn pair_filter(a: u16, b: u16) -> (u16, u16) {
    let mask = !(a ^ b) & 0x7FF;
    (a & mask, mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_big_endian_quarter_rpm() {
        // 0x0DAC = 3500 → 875 RPM (idle).
        assert_eq!(decode_rpm(0x202, &[0x0D, 0xAC, 0, 0, 0, 0, 0, 0]), Some(875.0));
        // 0x6D60 = 28 000 → 7000 RPM.
        assert_eq!(decode_rpm(0x202, &[0x6D, 0x60, 0x12, 0x34, 0, 0, 0, 0]), Some(7000.0));
        assert_eq!(decode_rpm(0x202, &[0, 0, 0, 0, 0, 0, 0, 0]), Some(0.0));
    }

    #[test]
    fn rejects_other_frames_and_bad_data() {
        assert_eq!(decode_rpm(0x201, &[0x0D, 0xAC]), None);
        assert_eq!(decode_rpm(0x202, &[0x0D]), None);
        assert_eq!(decode_rpm(0x202, &[]), None);
        assert_eq!(decode_rpm(0x202, &[0xFF, 0xFF, 0, 0, 0, 0, 0, 0]), None);
    }

    #[test]
    fn decodes_coolant_from_byte_0() {
        // 130 → 90 °C → 194 °F (warmed up); the other bytes don't matter.
        assert_eq!(decode_coolant_f(0x420, &[130, 0x12, 0x34, 0, 0, 0, 0xAB, 0xCD]), Some(194.0));
        // 140 → 100 °C → 212 °F.
        assert_eq!(decode_coolant_f(0x420, &[140, 0, 0, 0, 0, 0, 0, 0]), Some(212.0));
        // 40 → 0 °C → 32 °F; 0 → −40 °C = −40 °F.
        assert_eq!(decode_coolant_f(0x420, &[40, 0, 0, 0, 0, 0, 0, 0]), Some(32.0));
        assert_eq!(decode_coolant_f(0x420, &[0, 0, 0, 0, 0, 0, 0, 0]), Some(-40.0));
        // Far past any sane reading, but not the invalid fill: still shown.
        assert_eq!(decode_coolant_f(0x420, &[0xFE]), Some(c_to_f(214.0)));
    }

    #[test]
    fn rejects_other_frames_and_bad_coolant_data() {
        assert_eq!(decode_coolant_f(0x202, &[130, 0, 0, 0, 0, 0, 0, 0]), None);
        assert_eq!(decode_coolant_f(0x420, &[]), None);
        assert_eq!(decode_coolant_f(0x420, &[0xFF, 0, 0, 0, 0, 0, 0, 0]), None);
        // An RPM frame isn't a coolant frame, and vice versa.
        assert_eq!(decode_rpm(0x420, &[130, 0, 0, 0, 0, 0, 0, 0]), None);
    }

    #[test]
    fn decodes_map_from_byte_6_plus_2_kpa() {
        // The DBC author's bench frame: 0x61 = 97 → 99 kPa, as FORScan read it.
        assert_eq!(decode_map_kpa(0x0FD, &[0x21, 0x05, 0xF0, 0x00, 0x1E, 0x00, 0x61, 0x10]), Some(99.0));
        assert_eq!(decode_map_kpa(0x0FD, &[0, 0, 0, 0, 0, 0, 28, 0]), Some(30.0)); // idle
        // Past the stock sensor's 115 kPa, as the 3-bar sensor reads under boost.
        assert_eq!(decode_map_kpa(0x0FD, &[0, 0, 0, 0, 0, 0, 168, 0]), Some(170.0));
        assert_eq!(decode_map_kpa(0x0FD, &[0, 0, 0, 0, 0, 0, 0xFE, 0]), Some(256.0));
        assert_eq!(decode_map_kpa(0x0FD, &[0, 0, 0, 0, 0, 0, 98]), Some(100.0)); // 7 bytes suffice
    }

    #[test]
    fn rejects_other_frames_and_bad_map_data() {
        // The bench frame with the sensor unplugged: byte 6 is 0xFF.
        assert_eq!(decode_map_kpa(0x0FD, &[0x21, 0x05, 0x20, 0x00, 0x5F, 0xC0, 0xFF, 0x10]), None);
        assert_eq!(decode_map_kpa(0x0FD, &[0, 0, 0, 0, 0, 0]), None);
        assert_eq!(decode_map_kpa(0x0FD, &[]), None);
        assert_eq!(decode_map_kpa(0x0FE, &[0, 0, 0, 0, 0, 0, 97, 0]), None);
    }

    #[test]
    fn decodes_baro_from_bytes_4_and_5() {
        // The DBC author's bench frame: 0xE65 = 3685 → 101.5 kPa (FORScan: 101.0).
        assert_eq!(decode_baro_kpa(0x166, &[0x00, 0x34, 0xD2, 0x00, 0x0E, 0x65, 0x00, 0x00]), Some(101.5));
        // Byte 4's high nibble isn't part of the value.
        assert_eq!(decode_baro_kpa(0x166, &[0, 0, 0, 0, 0xFE, 0x65, 0, 0]), Some(101.5));
        // The summit of Pikes Peak (about 4.3 km): 0xCC1 = 3265 → 59.5 kPa.
        assert_eq!(decode_baro_kpa(0x166, &[0, 0, 0, 0, 0x0C, 0xC1, 0, 0]), Some(59.5));
        // The valid range's ends are exact: 0xC62 = 3170 → 50.0, 0xEBA = 3770 → 110.0.
        assert_eq!(decode_baro_kpa(0x166, &[0, 0, 0, 0, 0x0C, 0x62, 0, 0]), Some(50.0));
        assert_eq!(decode_baro_kpa(0x166, &[0, 0, 0, 0, 0x0E, 0xBA, 0, 0]), Some(110.0));
    }

    #[test]
    fn rejects_other_frames_and_implausible_baro() {
        assert_eq!(decode_baro_kpa(0x166, &[0, 0, 0, 0, 0x0C, 0x61, 0, 0]), None); // 49.9
        assert_eq!(decode_baro_kpa(0x166, &[0, 0, 0, 0, 0x0E, 0xBB, 0, 0]), None); // 110.1
        assert_eq!(decode_baro_kpa(0x166, &[0; 8]), None); // −267 kPa
        assert_eq!(decode_baro_kpa(0x166, &[0, 0, 0, 0, 0x0F, 0xFF, 0, 0]), None); // 142.5 kPa
        assert_eq!(decode_baro_kpa(0x166, &[0, 0, 0, 0, 0x0E]), None); // too short
        assert_eq!(decode_baro_kpa(0x165, &[0, 0, 0, 0, 0x0E, 0x65, 0, 0]), None);
    }

    #[test]
    fn boost_is_map_minus_baro_in_psi() {
        assert_eq!(boost_psi(101.5, 101.5), 0.0);
        assert!((boost_psi(170.45, 101.5) - 10.0).abs() < 0.01); // 68.95 kPa = 10 psi
        assert!((boost_psi(30.0, 90.0) + 8.702).abs() < 0.01); // idle vacuum at altitude
    }

    #[test]
    fn a_zero_map_offset_would_read_high_at_key_on() {
        // Key on, engine off, at 100.0 kPa. If the ECU really sent MAP with no
        // offset (raw 100), adding 2 would put it 2 kPa high: about +0.3 psi.
        let map = decode_map_kpa(MAP_ID, &[0, 0, 0, 0, 0, 0, 100]).unwrap();
        assert!((boost_psi(map, 100.0) - 0.29).abs() < 0.01);
    }

    #[test]
    fn decodes_gear_number_from_byte_2_bits_3_to_1() {
        let frame = |b2| [0x21, 0x05, b2, 0x00, 0x1E, 0x00, 0x61, 0x10];
        assert_eq!(decode_gear_number(0x0FD, &frame(0x02)), Some(1));
        assert_eq!(decode_gear_number(0x0FD, &frame(0x06)), Some(3));
        assert_eq!(decode_gear_number(0x0FD, &frame(0x0C)), Some(6));
        assert_eq!(decode_gear_number(0x0FD, &frame(0x00)), Some(0));
        assert_eq!(decode_gear_number(0x0FD, &frame(0x0E)), Some(7));
        // The counter in the high nibble and bit 0 aren't part of it.
        assert_eq!(decode_gear_number(0x0FD, &frame(0xF6)), Some(3));
        assert_eq!(decode_gear_number(0x0FD, &frame(0x07)), Some(3));
        // The same frame still carries MAP.
        assert_eq!(decode_map_kpa(0x0FD, &frame(0x06)), Some(99.0));
    }

    #[test]
    fn rejects_other_frames_and_short_gear_data() {
        assert_eq!(decode_gear_number(0x0FC, &[0, 0, 0x06, 0, 0, 0, 0, 0]), None);
        assert_eq!(decode_gear_number(0x0FD, &[0, 0]), None);
        assert_eq!(decode_gear_number(0x0FD, &[]), None);
    }

    #[test]
    fn decodes_shift_status_from_0x165() {
        let s = decode_shift_status(0x165, &[0, 0, 23, 0x00, 0x08, 0, 0x0B, 0x20]).unwrap();
        assert_eq!(s, ShiftStatus { clutch: 23, reverse_bits: 0, select: 1, reverse_select: 0, ratio: 0x0B20 });
        assert!(!s.neutral() && !s.reverse());
        // Neutral: byte 4 = 0x10 (select 2).
        assert!(decode_shift_status(0x165, &[0, 0, 22, 0, 0x10, 0, 0x13, 0]).unwrap().neutral());
        // Reverse: byte 3 bits 0 and 1 together; bit 1 alone doesn't count.
        assert!(decode_shift_status(0x165, &[0, 0, 0, 0x03, 0x08, 0, 0, 0]).unwrap().reverse());
        assert!(!decode_shift_status(0x165, &[0, 0, 0, 0x02, 0x08, 0, 0, 0]).unwrap().reverse());
        // PR #32's reverse byte 4 = 0xC8 reads as "in gear", not neutral.
        assert!(!decode_shift_status(0x165, &[0, 0, 0, 0, 0xC8, 0, 0, 0]).unwrap().neutral());
    }

    #[test]
    fn cruise_control_on_is_not_reverse() {
        // Both ND DBCs make all of byte 3 a cruise-control field, 1 = on.
        assert!(!decode_shift_status(0x165, &[0, 0, 23, 0x01, 0x08, 0, 0x05, 0]).unwrap().reverse());
        // The ND1 DBC saw bits 0 and 1 both set in reverse.
        assert!(decode_shift_status(0x165, &[0, 0, 23, 0x03, 0x08, 0, 0, 0]).unwrap().reverse());
    }

    #[test]
    fn decodes_pr_32s_reverse_select_bits() {
        // Byte 4, bits 7–6: 3 with reverse applied (0xC8), 0 in gear (0x08).
        assert_eq!(decode_shift_status(0x165, &[0, 0, 0, 0, 0xC8, 0, 0, 0]).unwrap().reverse_select, 3);
        assert_eq!(decode_shift_status(0x165, &[0, 0, 0, 0, 0x08, 0, 0, 0]).unwrap().reverse_select, 0);
    }

    #[test]
    fn rejects_other_frames_and_short_shift_data() {
        assert_eq!(decode_shift_status(0x166, &[0; 8]), None);
        assert_eq!(decode_shift_status(0x165, &[0; 7]), None);
    }

    #[test]
    fn hardware_filter_passes_every_decoded_frame() {
        for id in [RPM_ID, COOLANT_ID, MAP_ID, BARO_ID, SHIFT_ID] {
            let passes = FILTER_PAIRS.iter().any(|&(a, b)| {
                let (code, mask) = pair_filter(a, b);
                id & mask == code
            });
            assert!(passes, "0x{id:03x} is filtered out");
        }
        // Each half passes at most 64 of the 2048 IDs.
        for (a, b) in FILTER_PAIRS {
            let (_, mask) = pair_filter(a, b);
            assert!(mask.count_ones() >= 5, "0x{a:03x}/0x{b:03x}: mask 0x{mask:03x}");
        }
    }
}
