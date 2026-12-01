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
//!   MX-5s (ND1 and ND2);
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
}
