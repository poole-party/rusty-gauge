//! The 1.75" panel: a 466×466 round AMOLED with a CO5300 controller on QSPI.
//!
//! | Signal | GPIO |
//! |---|---|
//! | QSPI CS / SCLK | 12 / 38 |
//! | QSPI SIO0–SIO3 | 4–7 |
//! | RESET (active low, direct, no expander) | 39 |
//! | TE (tearing effect: each update waits for it) | 13 |
//!
//! Pins from `HARDWARE_REFERENCE.md`; the init sequence and the 6-column gap
//! from the BSP's `lcd_init_cmds[]` and `esp_lcd_panel_set_gap(…, 0x06, 0)`,
//! both in github.com/waveshareteam/ESP32-S3-Touch-AMOLED-1.75.

use gauge_firmware::panel::Step::{self, Cmd, DelayMs};

/// Where the visible 466×466 area starts in the controller's memory
/// (columns, rows).
pub const GAP: (u16, u16) = (6, 0);

/// Waveshare's init sequence, except that brightness (0x51) starts at zero so
/// the panel stays dark until the first frame has been sent.
#[rustfmt::skip]
pub const INIT: &[Step] = &[
    Cmd(0xFE, &[0x20]),                     // manufacturer command page
    Cmd(0x19, &[0x10]),
    Cmd(0x1C, &[0xA0]),
    Cmd(0xFE, &[0x00]),                     // back to the user command set
    Cmd(0xC4, &[0x80]),
    Cmd(0x3A, &[0x55]),                     // 16-bit RGB565 pixels
    Cmd(0x35, &[0x00]),                     // tearing-effect output on (V-blank)
    Cmd(0x53, &[0x20]),                     // brightness control on
    Cmd(0x51, &[0x00]),                     // brightness 0 (Waveshare: 0xFF)
    Cmd(0x63, &[0xFF]),
    Cmd(0x2A, &[0x00, 0x06, 0x01, 0xD7]),   // columns 6–471
    Cmd(0x2B, &[0x00, 0x00, 0x01, 0xD1]),   // rows 0–465
    DelayMs(600),
    Cmd(0x11, &[]),                         // sleep out
    DelayMs(600),
    Cmd(0x29, &[]),                         // display on
];
