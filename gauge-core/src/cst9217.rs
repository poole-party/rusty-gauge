//! Decoding the CST9217 touch controller's report frame.
//!
//! The controller answers a read of register `0xD000` with a 15-byte frame.
//! Only the first touch point is used here; multi-touch isn't needed. The
//! I2C side (reset, the chip check and the reads) is `gauge_firmware::cst9217`;
//! this part lives in gauge-core so it is tested on the host.
//!
//! Sources: lewisxhe's SensorLib (`TouchDrvCST92xx`) and Waveshare's
//! `esp_lcd_touch_cst9217`.

/// Bytes in one frame: two touch points of five bytes, plus five.
pub const FRAME_LEN: usize = 15;

/// At byte 6 when the frame holds a fresh report. The host writes it back to
/// acknowledge the report.
pub const ACK: u8 = 0xAB;

/// Byte 0's low nibble while the point is touching.
const EVENT_TOUCHING: u8 = 0x06;

/// The frame holds no fresh report, so says nothing about the finger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoReport;

/// The first touch point, in the controller's coordinates, or `None` when
/// nothing is touching.
///
/// Byte 0 holds the point's finger id (high nibble) and event (low nibble),
/// byte 5 the number of points (low 7 bits). X and Y are 12 bits each: their
/// high 8 bits in bytes 1 and 2, their low 4 bits in byte 3 (X high, Y low).
pub fn decode(frame: &[u8; FRAME_LEN]) -> Result<Option<(i32, i32)>, NoReport> {
    if frame[6] != ACK || frame[0] == ACK {
        return Err(NoReport);
    }
    if frame[5] & 0x7F == 0 || frame[0] & 0x0F != EVENT_TOUCHING {
        return Ok(None);
    }
    let x = (frame[1] as i32) << 4 | (frame[3] >> 4) as i32;
    let y = (frame[2] as i32) << 4 | (frame[3] & 0x0F) as i32;
    Ok(Some((x, y)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One finger touching at x = 0x12C (300), y = 0x064 (100): the high 8 bits
    /// in bytes 1 and 2, the low 4 bits packed in byte 3.
    const TOUCHING: [u8; FRAME_LEN] = [0x06, 0x12, 0x06, 0xC4, 0x00, 0x01, ACK, 0, 0, 0, 0, 0, 0, 0, 0];

    #[test]
    fn touching_report_gives_point_zero() {
        assert_eq!(decode(&TOUCHING), Ok(Some((300, 100))));
        let mut f = TOUCHING;
        f[1..4].copy_from_slice(&[0xFF, 0xFF, 0xFF]);
        assert_eq!(decode(&f), Ok(Some((4095, 4095))));
    }

    #[test]
    fn frames_without_a_fresh_report_are_no_report() {
        let mut f = TOUCHING;
        f[6] = 0x00;
        assert_eq!(decode(&f), Err(NoReport));
        let mut f = TOUCHING;
        f[0] = ACK;
        assert_eq!(decode(&f), Err(NoReport));
        assert_eq!(decode(&[ACK; FRAME_LEN]), Err(NoReport));
    }

    #[test]
    fn reports_without_a_touching_point_are_none() {
        let mut f = TOUCHING;
        f[5] = 0x00; // no points
        assert_eq!(decode(&f), Ok(None));
        let mut f = TOUCHING;
        f[0] = 0x00; // finger 0, event 0: lifted
        assert_eq!(decode(&f), Ok(None));
        let mut f = TOUCHING;
        f[0] = 0x01; // an event other than touching
        assert_eq!(decode(&f), Ok(None));
    }

    #[test]
    fn point_count_ignores_top_bit() {
        let mut f = TOUCHING;
        f[5] = 0x81;
        assert_eq!(decode(&f), Ok(Some((300, 100))));
        f[5] = 0x80;
        assert_eq!(decode(&f), Ok(None));
    }
}
