//! ST7701S panel controller setup.
//!
//! The ST7701S takes pixels over the parallel RGB bus but is configured over a
//! separate 3-wire SPI port: 9-bit words, a D/C bit (0 = command, 1 = data)
//! followed by the byte MSB first, sampled on the rising clock edge. The port
//! is only used once at boot, so it is bit-banged.
//!
//! The init sequence belongs to the panel glass, so each board supplies its
//! own; resetting the panel and driving its chip select are the board's job too.

use core::iter::once;

use embassy_time::Timer;
use esp_hal::{
    delay::Delay,
    gpio::{Level, Output, OutputConfig, OutputPin},
};

/// One step of an init sequence.
pub enum Step {
    /// A command byte and its parameters.
    Cmd(u8, &'static [u8]),
    DelayMs(u64),
}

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

/// Sends `steps` over the 3-wire SPI port on `sda`/`scl`. Chip select must
/// already be asserted.
pub async fn send(sda: impl OutputPin + 'static, scl: impl OutputPin + 'static, steps: &[Step]) {
    let mut spi = Spi9 {
        sda: Output::new(sda, Level::Low, OutputConfig::default()),
        scl: Output::new(scl, Level::Low, OutputConfig::default()),
        delay: Delay::new(),
    };
    for step in steps {
        match *step {
            Step::Cmd(cmd, args) => {
                spi.write(false, cmd);
                for &a in args {
                    spi.write(true, a);
                }
            }
            Step::DelayMs(ms) => Timer::after_millis(ms).await,
        }
    }
}
