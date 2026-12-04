//! The 2.1" panel: an ST7701S configured over 3-wire SPI (GPIO1/GPIO2, chip
//! select on expander pin EXIO3), then fed over the 16-bit RGB bus, with its
//! backlight on PWM.
//!
//! The init sequence and timing come from Waveshare's ESP-IDF demo for this
//! board (`ST7701S_screen_init`, type 1 = 2.1 inch).

use esp_hal::{
    gpio::{Level, OutputPin},
    lcd_cam::lcd::{
        ClockMode,
        Phase,
        Polarity,
        dpi::{Config, Format, FrameTiming},
    },
    ledc::{LowSpeed, channel::{Channel, ChannelIFace}},
    time::Rate,
};
use embassy_time::Timer;
use gauge_core::{HEIGHT, WIDTH, geom::Rect};
use gauge_firmware::{
    i2c::I2cError,
    panel::Panel,
    rgb::{Display, StreamStats},
    st7701::{
        self,
        Step::{self, Cmd, DelayMs},
    },
    tca9554::Tca9554,
};

use crate::exio;

#[rustfmt::skip]
pub const INIT: &[Step] = &[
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

/// Resets the panel and runs its init sequence, leaving chip select asserted.
/// Call [`deselect`] once the RGB bus is running.
pub async fn init(expander: &mut Tca9554, sda: impl OutputPin + 'static, scl: impl OutputPin + 'static) -> Result<(), I2cError> {
    expander.pulse_low(exio::LCD_RST, 10, 50).await?;

    // Chip select is active low and stays asserted for the whole sequence.
    expander.set(exio::LCD_CS, true).await?;
    Timer::after_millis(10).await;
    expander.set(exio::LCD_CS, false).await?;
    Timer::after_millis(50).await;

    st7701::send(sda, scl, INIT).await;
    Ok(())
}

/// Releases the panel's chip select.
pub async fn deselect(expander: &mut Tca9554) -> Result<(), I2cError> {
    expander.set(exio::LCD_CS, true).await
}

/// Panel timing from Waveshare's demo: HSYNC 8 + back porch 10 + 480 + front
/// porch 50, VSYNC 3 + back porch 8 + 480 + front porch 8. At 16 MHz that is
/// about 58 frames per second. Waveshare uses 18 MHz; a little slower leaves
/// more PSRAM bandwidth for the CPU.
pub fn dpi_config() -> Config {
    const HSYNC: usize = 8;
    const HBP: usize = 10;
    const HFP: usize = 50;
    const VSYNC: usize = 3;
    const VBP: usize = 8;
    const VFP: usize = 8;
    Config::default()
        .with_clock_mode(ClockMode { polarity: Polarity::IdleLow, phase: Phase::ShiftLow })
        .with_frequency(Rate::from_mhz(16))
        .with_format(Format { enable_2byte_mode: true, ..Default::default() })
        .with_timing(FrameTiming {
            horizontal_active_width: WIDTH,
            horizontal_total_width: HSYNC + HBP + WIDTH + HFP,
            // esp-hal's "front porch" is the blanking before active pixels.
            horizontal_blank_front_porch: HSYNC + HBP,
            vertical_active_height: HEIGHT,
            vertical_total_height: VSYNC + VBP + HEIGHT + VFP,
            vertical_blank_front_porch: VSYNC + VBP,
            hsync_width: HSYNC,
            vsync_width: VSYNC,
            hsync_position: 0,
        })
        .with_vsync_idle_level(Level::High)
        .with_hsync_idle_level(Level::High)
        .with_de_idle_level(Level::Low)
        .with_disable_black_region(false)
}

/// The RGB stream plus the PWM backlight, as the frame loop sees them.
pub struct Lcd21Panel<'a> {
    display: Display,
    backlight: Channel<'a, LowSpeed>,
    /// Counters at the previous [`Panel::stats_since_last`].
    last: StreamStats,
}

impl<'a> Lcd21Panel<'a> {
    pub fn new(display: Display, backlight: Channel<'a, LowSpeed>) -> Self {
        Self { display, backlight, last: StreamStats::now() }
    }
}

impl Panel for Lcd21Panel<'_> {
    type Stats = StreamStats;

    fn back_pixels(&mut self) -> &mut [u16] {
        self.display.back_pixels()
    }

    async fn present(&mut self, dirty: &[Rect]) {
        self.display.present(dirty).await;
    }

    async fn set_brightness(&mut self, pct: u8) {
        self.backlight.set_duty(pct.min(100)).expect("backlight");
    }

    fn stats_since_last(&mut self) -> StreamStats {
        let now = StreamStats::now();
        let since = now.since(self.last);
        self.last = now;
        since
    }
}
