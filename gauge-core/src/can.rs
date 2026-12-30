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
//! - "the ND2 repo": <https://github.com/gitgc/mx5-miata-nd2-obd-can>, logged
//!   on 2020–2021 US ND2s (2.0 L) and checked against OBD-II PIDs;
//! - "the 2015 DBC": `MAZDA_MX-5_2015_1.5L_MT_JP.dbc` from
//!   <https://github.com/takakka/CAN_DBC_MAZDA_MX-5_2015>, the ND DBC checked
//!   against and extended on its author's 2015 ND1;
//! - "opendbc": comma.ai's `mazda_2017.dbc` (<https://github.com/commaai/opendbc>)
//!   for the CX-5, CX-9, Mazda 3 and Mazda 6, which share the MX-5's
//!   electrical architecture.

use crate::link;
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

/// With no coolant frame for this long, the reading is treated as lost. The
/// ECU sends 0x420 about 10 times a second, but coolant temperature changes
/// slowly, so a generous timeout costs nothing.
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
// Intake air temperature: 0x4FA, byte 4, in whole °C offset by 40, like
// coolant. The ND DBC has it as `IAT_Sensor_No1`, which its author checked on
// a bench ECU against intake air temperature sensor No. 1, the one before the
// throttle (issue #1). The ND2 repo agrees on the byte and the offset, and
// found it tracks OBD-II PID 0x0F within 1 °C; it also notes that 0x420 byte
// 4, which some lists give as intake air temperature, is a status byte.
// Sensor No. 2, in the manifold after the throttle, isn't on this bus (the ND
// DBC's issue #9). Sensor No. 1 sits in the MAF housing; on this car that is
// on the charge pipe after the intercooler, so it reads the air the engine
// actually gets.

/// The frame carrying intake air temperature (sensor No. 1).
pub const INTAKE_ID: u16 = 0x4FA;
pub const INTAKE_OFFSET_C: f32 = -40.0;
/// Mazda's fill for a field that isn't valid, as for coolant. Every other
/// value is shown, even off the top of the scale.
pub const INTAKE_INVALID: u8 = 0xFF;

/// With no intake air temperature frame for this long, the reading is treated
/// as lost. The ECU sends 0x4FA about 10 times a second.
pub const INTAKE_TIMEOUT_MS: u64 = 1000;

/// Intake air temperature in °F from a frame, if `id` is the intake air
/// temperature frame and its data is valid.
pub fn decode_intake_f(id: u16, data: &[u8]) -> Option<f32> {
    if id != INTAKE_ID {
        return None;
    }
    let &[_, _, _, _, raw, ..] = data else { return None };
    (raw != INTAKE_INVALID).then(|| c_to_f(raw as f32 + INTAKE_OFFSET_C))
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
/// gearbox's gear).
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
// Headlights: 0x09A, the body computer's lamp states, high nibble of byte 0.
// The 2015 DBC's author saw 0 with the lamps off, 2 with the parking lamps, 3
// with the low beams and 12 with the high beams; the ND DBC has the same four
// codes. opendbc splits the nibble into two fields, `LOW_BEAMS` (bits 5–4) and
// `HIGH_BEAMS` (bits 7–6), which fits: of the low field, bit 5 is the parking
// lamps and bit 4 the low beams. So the headlights are on with bit 4 or either
// high beam bit set, in combinations nobody has listed too. These are the lamps
// themselves, not the stalk (0x091), so AUTO counts once it turns them on.
// Whether flashing the high beams by day also sends 12 isn't known:
// `brightness::Headlights` waits out anything that short. If the display
// doesn't dim, this nibble is the one to log.

/// The frame carrying the exterior lamps' states (it also carries the turn
/// signals and whether the dash is on its night lighting).
pub const LIGHTS_ID: u16 = 0x09A;
/// Byte 0's bits for the low beams and the high beams. Not the parking lamps
/// (0x20): they alone aren't the headlights.
pub const HEADLIGHT_BITS: u8 = 0x10 | 0xC0;

/// With no lights frame for this long, their state is no longer known. opendbc
/// expects 0x09A 10 times a second.
pub const LIGHTS_TIMEOUT_MS: u64 = 2000;

/// Whether the headlights are on, from a frame, if `id` is the lights frame.
pub fn decode_headlights(id: u16, data: &[u8]) -> Option<bool> {
    if id != LIGHTS_ID {
        return None;
    }
    let &[lamps, ..] = data else { return None };
    Some(lamps & HEADLIGHT_BITS != 0)
}

// ---------------------------------------------------------------------------
// The controller's hardware filter. Its dual filter has two parts, each
// matching an ID against a code under a mask, so each part takes a group of the
// frames above. The groups are chosen to let through as few other IDs as
// possible: 128 + 64 of the 2048, and of the IDs seen on an ND1's bus, only
// those in `ND1_PASSED` besides these six and the hub's heartbeat and engine
// frames (0x600 and 0x602, which the first group's mask already passes).

/// The frames the gauge decodes, in the groups the two filter parts pass.
pub const FILTER_GROUPS: [&[u16]; 2] = [&[RPM_ID, COOLANT_ID, BARO_ID, link::HEARTBEAT_ID, link::ENGINE_ID], &[MAP_ID, INTAKE_ID, LIGHTS_ID]];

/// The IDs in the 2015 DBC, an ND1's, that [`FILTER_GROUPS`] lets through
/// though nothing here decodes them.
#[cfg(test)]
pub(crate) const ND1_PASSED: [u16; 14] = [0x09B, 0x09D, 0x09E, 0x09F, 0x200, 0x240, 0x340, 0x342, 0x49C, 0x4D9, 0x4DA, 0x4DB, 0x4DC, 0x4FE];

/// A filter code and mask (a set mask bit must match the code) that pass the
/// 11-bit IDs in `ids`. They also pass any ID that differs from the first only
/// in bits where some of `ids` differ; the decoders drop those frames.
pub const fn group_filter(ids: &[u16]) -> (u16, u16) {
    let mut mask = 0x7FF;
    let mut i = 1;
    while i < ids.len() {
        mask &= !(ids[0] ^ ids[i]);
        i += 1;
    }
    (ids[0] & mask, mask)
}

/// Whether the dual filter made of `groups` lets `id` through.
#[cfg(test)]
pub(crate) fn filter_passes(groups: [&[u16]; 2], id: u16) -> bool {
    groups.map(group_filter).iter().any(|&(code, mask)| id & mask == code)
}

/// How many of the 2048 IDs each of `groups` lets through: 2 to the power of
/// the bits its mask leaves free.
#[cfg(test)]
pub(crate) fn filter_counts(groups: [&[u16]; 2]) -> [u32; 2] {
    groups.map(|ids| 1 << (11 - group_filter(ids).1.count_ones()))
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
    fn decodes_intake_from_byte_4() {
        // 75 → 35 °C → 95 °F; the other bytes don't matter.
        assert_eq!(decode_intake_f(0x4FA, &[0x12, 0x34, 0x56, 0x78, 75, 0xAB, 0xCD, 0xEF]), Some(95.0));
        assert_eq!(decode_intake_f(0x4FA, &[0, 0, 0, 0, 40, 0, 0, 0]), Some(32.0)); // 0 °C
        assert_eq!(decode_intake_f(0x4FA, &[0, 0, 0, 0, 0]), Some(-40.0)); // 5 bytes suffice
        assert_eq!(decode_intake_f(0x4FA, &[0, 0, 0, 0, 0xFE, 0, 0, 0]), Some(c_to_f(214.0))); // off the scale, still shown
    }

    #[test]
    fn rejects_other_frames_and_bad_intake_data() {
        assert_eq!(decode_intake_f(0x4FA, &[0, 0, 0, 0, 0xFF, 0, 0, 0]), None);
        assert_eq!(decode_intake_f(0x4FA, &[0, 0, 0, 0]), None);
        assert_eq!(decode_intake_f(0x4FA, &[]), None);
        // 0x420 byte 4 is a status byte, not intake air temperature.
        assert_eq!(decode_intake_f(0x420, &[0, 0, 0, 0, 75, 0, 0, 0]), None);
    }

    #[test]
    fn decodes_the_headlights_from_byte_0s_high_nibble() {
        let on = |lamps: u8| decode_headlights(0x09A, &[lamps, 0, 0, 0, 0, 0, 0, 0]);
        // The codes seen on a car: off, parking lamps, low beams, high beams.
        assert_eq!([0x00, 0x20, 0x30, 0xC0].map(on), [Some(false), Some(false), Some(true), Some(true)]);
        // High beams over the low ones, if the car ever sends both.
        assert_eq!(on(0xF0), Some(true));
        // The low nibble is other things (the front fog lamps' relay is bit 3),
        // and so are the other bytes: the turn signals, the dash's night lighting.
        assert_eq!(on(0x0F), Some(false));
        assert_eq!(decode_headlights(0x09A, &[0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]), Some(false));
        assert_eq!(decode_headlights(0x09A, &[0x30]), Some(true)); // 1 byte suffices
    }

    #[test]
    fn rejects_other_frames_and_empty_lights_data() {
        assert_eq!(decode_headlights(0x09A, &[]), None);
        assert_eq!(decode_headlights(0x091, &[0x30, 0, 0, 0, 0, 0, 0, 0]), None); // the stalk
        assert_eq!(decode_headlights(0x0FD, &[0x30, 0, 0, 0, 0, 0, 0, 0]), None);
    }

    #[test]
    fn hardware_filter_passes_every_decoded_frame() {
        for id in link::FORWARDED_IDS.into_iter().chain([link::HEARTBEAT_ID, link::ENGINE_ID]) {
            assert!(filter_passes(FILTER_GROUPS, id), "0x{id:03x} is filtered out");
        }
        // And the hub forwards or sends every frame the filter names: a car ID missing from
        // `link::FORWARDED_IDS` would show no reading behind the hub.
        for id in FILTER_GROUPS.concat() {
            assert!(link::allowed_on_display_bus(id), "0x{id:03x} isn't on the display bus");
        }
        assert_eq!(filter_counts(FILTER_GROUPS), [128, 64]);
        for id in ND1_PASSED {
            assert!(filter_passes(FILTER_GROUPS, id) && !link::allowed_on_display_bus(id), "0x{id:03x}");
        }
    }
}
