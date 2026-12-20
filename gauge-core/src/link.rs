//! The display bus: the frames between the hub and the displays.
//!
//! The hub (an ESP32-C6 on the car's CAN bus) feeds the displays over a second bus. All
//! multi-byte values are big-endian, like Mazda's. None of these IDs appears in any Mazda source
//! collected, all are below the diagnostic range, and all already pass the displays' first
//! hardware filter group.
//!
//! | ID | Sender | Frame | Rate |
//! |---|---|---|---|
//! | 0x600 | hub | heartbeat | every 100 ms |
//! | 0x602 | hub | engine readings | every 50 ms |
//! | 0x604, 0x606 | hub | reserved: tire pressures | none |
//! | 0x620 | display | mixture request | every 100 ms while asking |
//!
//! The hub also forwards the car's frames the displays decode ([`FORWARDED_IDS`]).
//!
//! - Heartbeat: `52 47` ("RG"), the protocol version, a rolling counter, a status byte (for logs),
//!   then three zero bytes.
//! - Engine readings: oil temperature (`i16`, 0.1 °F, `7F FF` for no reading), air-fuel ratio
//!   (`u16`, 0.01 AFR, `FF FF` for no reading), then the reserved oil pressure and two reserved
//!   bytes, all `FF`.
//! - Mixture request: the fixed [`REQUEST`], the same bytes from every display, so two requests
//!   that collide on the bus are bit-identical and both succeed.
//!
//! A display that sees any ID outside [`allowed_on_display_bus`] is on the car's bus.

use crate::can;

// ---------------------------------------------------------------------------
// IDs, rates and constants.

/// The hub's heartbeat.
pub const HEARTBEAT_ID: u16 = 0x600;
/// The hub's engine readings.
pub const ENGINE_ID: u16 = 0x602;
/// Reserved for the hub's tire pressures.
pub const TIRE_IDS: [u16; 2] = [0x604, 0x606];
/// A display's mixture request.
pub const REQUEST_ID: u16 = 0x620;

/// The first two bytes of the hub's heartbeat and of a request: "RG".
pub const MAGIC: [u8; 2] = [0x52, 0x47];
/// The protocol version.
pub const VERSION: u8 = 1;

pub const HEARTBEAT_PERIOD_MS: u64 = 100;
pub const ENGINE_PERIOD_MS: u64 = 50;
pub const REQUEST_PERIOD_MS: u64 = 100;
/// With no engine frame for this long, its readings are treated as lost.
pub const ENGINE_TIMEOUT_MS: u64 = 500;

/// Heartbeat status bit 0: the car's RPM frame is live.
pub const STATUS_RPM_LIVE: u8 = 0x01;
/// Heartbeat status bit 1: the hub is polling the mixture.
pub const STATUS_POLLING: u8 = 0x02;

/// The mixture request every display sends: the magic, the version, then 1 (mixture).
pub const REQUEST: [u8; 8] = [MAGIC[0], MAGIC[1], VERSION, 0x01, 0, 0, 0, 0];

/// The car's frames the hub forwards to the displays: those the displays decode.
pub const FORWARDED_IDS: [u16; 5] = [can::RPM_ID, can::COOLANT_ID, can::MAP_ID, can::BARO_ID, can::INTAKE_ID];

/// Whether `id` can appear on the display bus. Any other ID means the display is on the car's bus.
pub fn allowed_on_display_bus(id: u16) -> bool {
    FORWARDED_IDS.contains(&id) || id == HEARTBEAT_ID || id == ENGINE_ID || TIRE_IDS.contains(&id) || id == REQUEST_ID
}

// ---------------------------------------------------------------------------
// The frames.

/// The hub's heartbeat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heartbeat {
    pub counter: u8,
    pub status: u8,
}

/// Why a frame on [`HEARTBEAT_ID`] isn't a valid heartbeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadHeartbeat {
    /// Fewer than 8 bytes.
    Length,
    /// The first two bytes aren't [`MAGIC`].
    Magic,
    /// The hub speaks another protocol version.
    Version(u8),
}

impl Heartbeat {
    pub fn encode(&self) -> [u8; 8] {
        [MAGIC[0], MAGIC[1], VERSION, self.counter, self.status, 0, 0, 0]
    }

    /// Reads the first 8 bytes of `data`.
    pub fn decode(data: &[u8]) -> Result<Heartbeat, BadHeartbeat> {
        let &[m0, m1, version, counter, status, _, _, _, ..] = data else { return Err(BadHeartbeat::Length) };
        if [m0, m1] != MAGIC {
            return Err(BadHeartbeat::Magic);
        }
        if version != VERSION {
            return Err(BadHeartbeat::Version(version));
        }
        Ok(Heartbeat { counter, status })
    }
}

/// The hub's engine readings, each `None` for no reading.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EngineFrame {
    pub oil_temp_f: Option<f32>,
    pub afr: Option<f32>,
}

/// The oil temperature field's "no reading".
const OIL_NONE: i16 = 0x7FFF;
/// The air-fuel ratio field's "no reading".
const AFR_NONE: u16 = 0xFFFF;

impl EngineFrame {
    /// Readings past a field's range clamp short of its "no reading" value.
    pub fn encode(&self) -> [u8; 8] {
        let oil = match self.oil_temp_f {
            Some(f) => libm::roundf(f * 10.0).clamp(i16::MIN as f32, (OIL_NONE - 1) as f32) as i16,
            None => OIL_NONE,
        };
        let afr = match self.afr {
            Some(a) => libm::roundf(a * 100.0).clamp(0.0, (AFR_NONE - 1) as f32) as u16,
            None => AFR_NONE,
        };
        let [o0, o1] = oil.to_be_bytes();
        let [a0, a1] = afr.to_be_bytes();
        [o0, o1, a0, a1, 0xFF, 0xFF, 0xFF, 0xFF]
    }

    /// Reads the first 8 bytes of `data`.
    pub fn decode(data: &[u8]) -> Option<EngineFrame> {
        let &[o0, o1, a0, a1, _, _, _, _, ..] = data else { return None };
        let oil = i16::from_be_bytes([o0, o1]);
        let afr = u16::from_be_bytes([a0, a1]);
        Some(EngineFrame {
            oil_temp_f: (oil != OIL_NONE).then(|| oil as f32 / 10.0),
            afr: (afr != AFR_NONE).then(|| afr as f32 / 100.0),
        })
    }
}

// ---------------------------------------------------------------------------
// The display CAN task's decoders.

/// Oil temperature in °F from the hub's engine frame, if `id` is that frame and the field has a reading.
pub fn decode_oil_temp_f(id: u16, data: &[u8]) -> Option<f32> {
    if id != ENGINE_ID {
        return None;
    }
    EngineFrame::decode(data)?.oil_temp_f
}

/// Air-fuel ratio from the hub's engine frame, if `id` is that frame and the field has a reading.
pub fn decode_afr(id: u16, data: &[u8]) -> Option<f32> {
    if id != ENGINE_ID {
        return None;
    }
    EngineFrame::decode(data)?.afr
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heartbeat_bytes() {
        assert_eq!(Heartbeat { counter: 5, status: 0x03 }.encode(), [0x52, 0x47, 0x01, 0x05, 0x03, 0, 0, 0]);
        assert_eq!(Heartbeat::decode(&[0x52, 0x47, 0x01, 0xFF, 0x00, 0, 0, 0]), Ok(Heartbeat { counter: 0xFF, status: 0 }));
        assert_eq!(Heartbeat::decode(&[0x52, 0x47, 0x01, 0, 0, 0, 0]), Err(BadHeartbeat::Length));
        assert_eq!(Heartbeat::decode(&[0x52, 0x48, 0x01, 0, 0, 0, 0, 0]), Err(BadHeartbeat::Magic));
        assert_eq!(Heartbeat::decode(&[0x52, 0x47, 0x02, 0, 0, 0, 0, 0]), Err(BadHeartbeat::Version(2)));
    }

    #[test]
    fn engine_frame_bytes() {
        let f = EngineFrame { oil_temp_f: Some(212.0), afr: Some(14.7) };
        assert_eq!(f.encode(), [0x08, 0x48, 0x05, 0xBE, 0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(EngineFrame::decode(&f.encode()), Some(f));
        assert_eq!(EngineFrame::decode(&[0x08, 0x48, 0x05, 0xBE, 0xFF, 0xFF, 0xFF]), None); // 7 bytes
    }

    #[test]
    fn engine_frame_round_trips_negative_and_missing() {
        for (oil, afr) in [(Some(-20.5), None), (None, Some(29.4)), (None, None), (Some(-40.0), Some(10.06))] {
            let back = EngineFrame::decode(&EngineFrame { oil_temp_f: oil, afr }.encode()).unwrap();
            assert_eq!(back.oil_temp_f.map(|v| (v * 10.0).round()), oil.map(|v| (v * 10.0).round()));
            assert_eq!(back.afr.map(|v| (v * 100.0).round()), afr.map(|v| (v * 100.0).round()));
        }
        assert_eq!(EngineFrame { oil_temp_f: Some(-20.5), afr: None }.encode()[..4], [0xFF, 0x33, 0xFF, 0xFF]);
        // Readings past the field's range clamp short of the "no reading" value.
        assert_eq!(EngineFrame { oil_temp_f: Some(5000.0), afr: Some(900.0) }.encode()[..4], [0x7F, 0xFE, 0xFF, 0xFE]);
    }

    #[test]
    fn the_request_and_the_display_bus_ids() {
        assert_eq!(REQUEST, [0x52, 0x47, 0x01, 0x01, 0, 0, 0, 0]);
        for id in FORWARDED_IDS.into_iter().chain([HEARTBEAT_ID, ENGINE_ID, 0x604, 0x606, REQUEST_ID]) {
            assert!(allowed_on_display_bus(id), "0x{id:03x}");
        }
        // The other IDs an ND1's filter lets through.
        for id in [0x200, 0x240, 0x340, 0x342, 0x4FE, 0x7E8] {
            assert!(!allowed_on_display_bus(id), "0x{id:03x}");
        }
    }

    #[test]
    fn the_signal_decoders_check_the_id_and_the_field() {
        let frame = EngineFrame { oil_temp_f: Some(-20.5), afr: None }.encode();
        assert_eq!(decode_oil_temp_f(ENGINE_ID, &frame), Some(-20.5));
        assert_eq!(decode_afr(ENGINE_ID, &frame), None);
        let frame = EngineFrame { oil_temp_f: None, afr: Some(14.7) }.encode();
        assert_eq!(decode_oil_temp_f(ENGINE_ID, &frame), None);
        assert_eq!(decode_afr(ENGINE_ID, &frame), Some(14.7));
        assert_eq!(decode_afr(HEARTBEAT_ID, &frame), None);
        assert_eq!(decode_oil_temp_f(0x604, &frame), None);
    }
}
