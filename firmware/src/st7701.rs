//! ST7701S panel controller setup.
//!
//! The ST7701S takes pixels over the parallel RGB bus but is configured over a
//! separate 3-wire SPI port: 9-bit words, a D/C bit (0 = command, 1 = data)
//! followed by the byte MSB first, sampled on the rising clock edge. On this
//! board SDA/SCL are GPIO1/GPIO2 and chip select is expander pin EXIO3. The
//! port is only used once at boot, so it is bit-banged.
//!
//! The init sequence and timing come from Waveshare's ESP-IDF demo for this
//! board (`ST7701S_screen_init`, type 1 = 2.1 inch).

use core::iter::once;

use embassy_time::Timer;
use esp_hal::{
    delay::Delay,
    gpio::{Level, Output, OutputConfig, OutputPin},
};

use crate::board::{Expander, I2cError, exio};

enum Step {
    Cmd(u8, &'static [u8]),
    DelayMs(u64),
}
use Step::{Cmd, DelayMs};

#[rustfmt::skip]
const INIT: &[Step] = &[
    Cmd(0xFF, &[0x77, 0x01, 0x00, 0x00, 0x10]),         // command bank 0
    Cmd(0xC0, &[0x3B, 0x00]),                           // scan lines
    Cmd(0xC1, &[0x0B, 0x02]),                           // porches
    Cmd(0xC2, &[0x07, 0x02]),
    Cmd(0xCC, &[0x10]),
    Cmd(0xCD, &[0x08]),                                 // RGB format
    Cmd(0xB0, &[0x00, 0x11, 0x16, 0x0E, 0x11, 0x06, 0x05, 0x09, 0x08, 0x21, 0x06, 0x13, 0x10, 0x29, 0x31, 0x18]), // gamma +
    Cmd(0xB1, &[0x00, 0x11, 0x16, 0x0E, 0x11, 0x07, 0x05, 0x09, 0x09, 0x21, 0x05, 0x13, 0x11, 0x2A, 0x31, 0x18]), // gamma -
    Cmd(0xFF, &[0x77, 0x01, 0x00, 0x00, 0x11]),         // command bank 1
    Cmd(0xB0, &[0x6D]),                                 // VOP
    Cmd(0xB1, &[0x37]),                                 // VCOM
    Cmd(0xB2, &[0x81]),                                 // VGH
    Cmd(0xB3, &[0x80]),
    Cmd(0xB5, &[0x43]),                                 // VGL
    Cmd(0xB7, &[0x85]),
    Cmd(0xB8, &[0x20]),
    Cmd(0xC1, &[0x78]),
    Cmd(0xC2, &[0x78]),
    Cmd(0xD0, &[0x88]),
    Cmd(0xE0, &[0x00, 0x00, 0x02]),
    Cmd(0xE1, &[0x03, 0xA0, 0x00, 0x00, 0x04, 0xA0, 0x00, 0x00, 0x00, 0x20, 0x20]),
    Cmd(0xE2, &[0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]),
    Cmd(0xE3, &[0x00, 0x00, 0x11, 0x00]),
    Cmd(0xE4, &[0x22, 0x00]),
    Cmd(0xE5, &[0x05, 0xEC, 0xA0, 0xA0, 0x07, 0xEE, 0xA0, 0xA0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]),
    Cmd(0xE6, &[0x00, 0x00, 0x11, 0x00]),
    Cmd(0xE7, &[0x22, 0x00]),
    Cmd(0xE8, &[0x06, 0xED, 0xA0, 0xA0, 0x08, 0xEF, 0xA0, 0xA0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]),
    Cmd(0xEB, &[0x00, 0x00, 0x40, 0x40, 0x00, 0x00, 0x00]),
    Cmd(0xED, &[0xFF, 0xFF, 0xFF, 0xBA, 0x0A, 0xBF, 0x45, 0xFF, 0xFF, 0x54, 0xFB, 0xA0, 0xAB, 0xFF, 0xFF, 0xFF]),
    Cmd(0xEF, &[0x10, 0x0D, 0x04, 0x08, 0x3F, 0x1F]),
    Cmd(0xFF, &[0x77, 0x01, 0x00, 0x00, 0x13]),         // command bank 3
    Cmd(0xEF, &[0x08]),
    Cmd(0xFF, &[0x77, 0x01, 0x00, 0x00, 0x00]),         // back to the standard command set
    Cmd(0x36, &[0x00]),                                 // MADCTL: normal scan order
    Cmd(0x3A, &[0x66]),                                 // 18-bit interface (R0/B0 are unconnected)
    Cmd(0x11, &[]),                                     // sleep out
    DelayMs(480),
    Cmd(0x20, &[]),                                     // inversion off
    DelayMs(120),
    Cmd(0x29, &[]),                                     // display on
];

/// Bit-banged 9-bit SPI writer.
struct Spi9<'d> {
    sda: Output<'d>,
    scl: Output<'d>,
    delay: Delay,
}

impl Spi9<'_> {
    fn write(&mut self, data: bool, byte: u8) {
        for bit in once(data).chain((0..8).rev().map(|i| (byte >> i) & 1 != 0)) {
            self.scl.set_low();
            self.sda.set_level(Level::from(bit));
            self.delay.delay_micros(1);
            self.scl.set_high();
            self.delay.delay_micros(1);
        }
        self.scl.set_low();
    }
}

/// Resets the panel and runs its init sequence, leaving chip select asserted.
/// Call [`deselect`] once the RGB bus is running.
pub async fn init(expander: &mut Expander, sda: impl OutputPin + 'static, scl: impl OutputPin + 'static) -> Result<(), I2cError> {
    expander.pulse_low(exio::LCD_RST, 10, 50).await?;

    // Chip select is active low and stays asserted for the whole sequence.
    expander.set(exio::LCD_CS, true).await?;
    Timer::after_millis(10).await;
    expander.set(exio::LCD_CS, false).await?;
    Timer::after_millis(50).await;

    let mut spi = Spi9 {
        sda: Output::new(sda, Level::Low, OutputConfig::default()),
        scl: Output::new(scl, Level::Low, OutputConfig::default()),
        delay: Delay::new(),
    };
    for step in INIT {
        match *step {
            Cmd(cmd, args) => {
                spi.write(false, cmd);
                for &a in args {
                    spi.write(true, a);
                }
            }
            DelayMs(ms) => Timer::after_millis(ms).await,
        }
    }
    Ok(())
}

/// Releases the panel's chip select.
pub async fn deselect(expander: &mut Expander) -> Result<(), I2cError> {
    expander.set(exio::LCD_CS, true).await
}
