//! What the TCA9554 expander's pins do on this board. The schematic calls them
//! EXIO1–EXIO8; they are bits 0–7.

pub const LCD_RST: u8 = 1 << 0;
pub const TP_RST: u8 = 1 << 1;
pub const LCD_CS: u8 = 1 << 2;
pub const SD_CS: u8 = 1 << 3;
pub const BUZZER: u8 = 1 << 7;
/// EXIO5–7 are interrupt lines from the IMU and RTC.
pub const INPUTS: u8 = 0b0111_0000;

/// Levels at start-up: resets and chip selects released, buzzer off.
pub const INITIAL: u8 = LCD_RST | TP_RST | LCD_CS | SD_CS;
const _: () = assert!(INITIAL & BUZZER == 0, "the buzzer must start off");
