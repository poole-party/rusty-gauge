//! The OBD-II request and reply the hub uses to read the air-fuel ratio from the engine computer.
//!
//! PID 0x34 is the wide-range oxygen sensor's equivalence ratio: the request is a single frame
//! `02 01 34` to 0x7E0 (the engine computer), and the reply is `06 41 34 A B C D` on 0x7E8, where
//! λ = (A·256 + B) · 2 / 65536 (C and D, the sensor current, are not used). The air-fuel ratio is
//! λ times the stoichiometric ratio for gasoline, [`STOICH_AFR`].
//!
//! Evidence that this car answers: OBDb's 2016 MX-5 support list includes 0134, and its test data
//! has real 2016 replies of λ 0.685, 0.841, 0.891, 1.993 and 2.000. The last two are the sensor
//! topping out during fuel cut, about 29.3 to 29.4 AFR, which is shown as it is.

/// The engine computer's diagnostic request ID.
pub const REQUEST_ID: u16 = 0x7E0;
/// The engine computer's diagnostic reply ID.
pub const REPLY_ID: u16 = 0x7E8;
/// The PID for the wide-range oxygen sensor's equivalence ratio.
pub const PID_WIDE_O2: u8 = 0x34;
/// The air-fuel ratio at λ = 1 for gasoline.
pub const STOICH_AFR: f32 = 14.7;

/// The request for [`PID_WIDE_O2`]: a single frame, length 2, service 0x01, padded with zeros.
pub const MIXTURE_REQUEST: [u8; 8] = [0x02, 0x01, PID_WIDE_O2, 0, 0, 0, 0, 0];

/// What a frame on [`REPLY_ID`] is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reply {
    /// The answer to [`MIXTURE_REQUEST`].
    Mixture { afr: f32 },
    /// Anything else: another tester's traffic, a negative response, a multi-frame reply.
    Other,
}

/// Classifies the data of a frame on [`REPLY_ID`]. A mixture reply is at least 7 bytes starting
/// `06 41 34`; it may be padded to 8.
pub fn classify(data: &[u8]) -> Reply {
    let &[0x06, 0x41, PID_WIDE_O2, a, b, _, _, ..] = data else { return Reply::Other };
    let lambda = u16::from_be_bytes([a, b]) as f32 * 2.0 / 65536.0;
    Reply::Mixture { afr: lambda * STOICH_AFR }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_obdb_2016_mx5_replies() {
        for (data, lambda) in [
            ([0x06, 0x41, 0x34, 0x57, 0xA2, 0x7D, 0xB4], 0.685),
            ([0x06, 0x41, 0x34, 0x6B, 0xA7, 0x7F, 0x00], 0.841),
            ([0x06, 0x41, 0x34, 0x72, 0x00, 0x7F, 0x51], 0.891),
            ([0x06, 0x41, 0x34, 0xFF, 0x1A, 0x81, 0xE4], 1.993),
            ([0x06, 0x41, 0x34, 0xFF, 0xFF, 0x84, 0x00], 2.000),
        ] {
            let mut padded = [0x00u8; 8];
            padded[..7].copy_from_slice(&data);
            for frame in [&data[..], &padded[..]] {
                let Reply::Mixture { afr } = classify(frame) else { panic!("{frame:02x?} isn't a mixture reply") };
                assert!((afr - lambda * STOICH_AFR).abs() < 0.01, "{frame:02x?}: {afr}");
            }
        }
    }

    #[test]
    fn anything_else_on_0x7e8_is_another_tester() {
        assert_eq!(classify(&[0x04, 0x41, 0x0C, 0x1A, 0xF8, 0, 0, 0]), Reply::Other); // RPM PID
        assert_eq!(classify(&[0x03, 0x7F, 0x01, 0x31, 0, 0, 0, 0]), Reply::Other); // negative response
        assert_eq!(classify(&[0x10, 0x14, 0x49, 0x02, 0x01, 0x4A, 0x4D, 0x31]), Reply::Other); // multi-frame
        assert_eq!(classify(&[0x06, 0x41, 0x34, 0x57, 0xA2, 0x7D]), Reply::Other); // too short
        assert_eq!(classify(&[]), Reply::Other);
    }

    #[test]
    fn the_request_is_a_single_frame_for_pid_0x34() {
        assert_eq!(MIXTURE_REQUEST, [0x02, 0x01, 0x34, 0, 0, 0, 0, 0]);
    }
}
