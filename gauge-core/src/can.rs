//! Decoding the engine data the gauge reads off the car's CAN bus.
//!
//! The IDs and scaling are for the Mazda MX-5 ND high-speed CAN bus (500 kbit/s,
//! OBD-II pins 6 = CAN-H and 14 = CAN-L). All multi-byte values are big-endian.
//! Sources:
//! - the RaceCapture MX-5 CAN mapping sheet linked from
//!   <https://mx5things.blog/2017/02/18/can-bus-sniffer/>: ID 0x202, bytes 0–1
//!   are RPM, scaled by 707/2850 (≈ 0.248);
//! - a comment on that post decoding the same frame on a Mazda 6 SkyActiv:
//!   "Engine RPM x4", i.e. a raw value of 4 × RPM.
//!
//! The two agree to within 0.8 %. This uses the exact 1/4, which is the usual
//! Mazda encoding; if the readout disagrees with the car's own tachometer,
//! [`RPM_PER_COUNT`] is the number to adjust.

/// The bus bitrate, in bits per second.
pub const BITRATE: u32 = 500_000;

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
}
