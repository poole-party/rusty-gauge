//! CO5300 AMOLED controller over QSPI, as on the Waveshare ESP32-S3-Touch-AMOLED-1.75.
//!
//! The panel keeps its own copy of the frame, so unlike an RGB panel nothing
//! streams continuously: the CPU draws into one framebuffer in PSRAM and
//! [`Panel::present`] sends only the windows that changed. No double
//! buffering is needed.
//!
//! **Framing.** Every write is one SPI transaction: an opcode byte and a
//! 24-bit address on one line, then the data.
//! - Commands: opcode `0x02`, address `cmd << 8`, parameters on one line.
//! - Pixels: opcode `0x32`, address `0x2C00` (memory write) for the first
//!   chunk of a window and `0x3C00` (memory write continue) for the rest, data
//!   on four lines, RGB565 high byte first.
//!
//! Windows start and end on even coordinates; Waveshare's driver rounds them
//! the same way. Sources: Waveshare's BSP for the board and ESP-IDF's QSPI
//! panel drivers (SH8601/CO5300).
//!
//! Pixels are packed (and byte-swapped) into a buffer in internal RAM, which
//! the SPI DMA reads directly. Command parameters are staged there too: the
//! DMA can't read flash, where constant parameters live. Syncing to the tearing-effect signal comes
//! later; until then a large update can tear for one panel refresh.

use core::{alloc::Layout, fmt};

use allocator_api2::alloc::Allocator;
use embassy_time::{Instant, Timer};
use esp_hal::{
    Async,
    gpio::Output,
    spi::{
        Error,
        master::{Address, Command, DataMode, SpiDma},
    },
};
use gauge_core::{
    HEIGHT, WIDTH,
    geom::{Rect, SCREEN},
    window::{chunks, even_aligned, pack_be},
};

use crate::{
    panel::{Panel, Step},
    psram,
};

/// Size of the internal-RAM buffer pixels are packed into, and so the largest
/// single pixel transfer. Must hold at least one full row.
pub const BOUNCE_BYTES: usize = 16384;
const _: () = assert!(WIDTH * 2 <= BOUNCE_BYTES, "a full row must fit in the bounce buffer");

const OP_COMMAND: u16 = 0x02;
const OP_PIXELS_QUAD: u16 = 0x32;
const RAMWR: u32 = 0x2C << 8;
const RAMWRC: u32 = 0x3C << 8;
const CASET: u8 = 0x2A;
const RASET: u8 = 0x2B;
const BRIGHTNESS: u8 = 0x51;

/// Pixel pushes since the last [`Panel::stats_since_last`].
#[derive(Clone, Copy, Debug, Default)]
pub struct PushStats {
    pub pushes: u32,
    pub bytes: u32,
    pub slowest_us: u32,
}

impl fmt::Display for PushStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} pushes, {} KB, slowest {} us", self.pushes, self.bytes / 1024, self.slowest_us)
    }
}

pub struct Co5300Panel<'d> {
    spi: SpiDma<'d, Async>,
    /// Held high for the panel's whole life: dropping it could release the
    /// line and reset the panel.
    #[allow(dead_code, reason = "kept only so the reset line stays driven high")]
    reset: Output<'d>,
    /// Where the visible area starts in the controller's memory (columns, rows).
    gap: (u16, u16),
    fb: &'static mut [u16],
    bounce: &'static mut [u8],
    stats: PushStats,
}

impl<'d> Co5300Panel<'d> {
    /// Resets the panel (`reset` is active low and should start high) and runs
    /// `init`. The panel shows whatever its memory holds once `init` turns the
    /// display on, so `init` should leave the brightness at zero until the
    /// first frame is presented.
    pub async fn new(spi: SpiDma<'d, Async>, mut reset: Output<'d>, gap: (u16, u16), init: &[Step]) -> Result<Self, Error> {
        reset.set_low();
        Timer::after_millis(10).await;
        reset.set_high();
        Timer::after_millis(150).await;

        let layout = Layout::from_size_align(BOUNCE_BYTES, 4).expect("bounce layout");
        let bounce = esp_alloc::InternalMemory.allocate(layout).expect("internal RAM for the panel's bounce buffer");
        // SAFETY: freshly allocated, never freed.
        let bounce = unsafe { core::slice::from_raw_parts_mut(bounce.as_ptr().cast::<u8>(), BOUNCE_BYTES) };

        let mut panel = Self { spi, reset, gap, fb: psram::alloc_pixels(), bounce, stats: PushStats::default() };
        for step in init {
            match *step {
                Step::Cmd(cmd, params) => panel.command(cmd, params).await?,
                Step::DelayMs(ms) => Timer::after_millis(ms).await,
            }
        }
        Ok(panel)
    }

    /// Sends `cmd` with `params`. The parameters are copied into the bounce
    /// buffer first: constant ones (an init table) live in flash, which the SPI
    /// DMA can't read, and without a copy buffer esp-hal rejects them.
    async fn command(&mut self, cmd: u8, params: &[u8]) -> Result<(), Error> {
        let n = params.len();
        self.bounce[..n].copy_from_slice(params);
        self.spi
            .half_duplex_write_async(
                DataMode::Single,
                Command::_8Bit(OP_COMMAND, DataMode::Single),
                Address::_24Bit((cmd as u32) << 8, DataMode::Single),
                0,
                &self.bounce[..n],
            )
            .await
    }

    /// Sends window `r` (even-aligned, inside the screen) from the framebuffer.
    async fn push(&mut self, r: Rect) -> Result<(), Error> {
        let span = |start: i32, end: i32, gap: u16| {
            let [a, b] = (start as u16 + gap).to_be_bytes();
            let [c, d] = ((end - 1) as u16 + gap).to_be_bytes();
            [a, b, c, d]
        };
        self.command(CASET, &span(r.x0, r.x1, self.gap.0)).await?;
        self.command(RASET, &span(r.y0, r.y1, self.gap.1)).await?;

        let row_bytes = r.width() as usize * 2;
        for (i, rows) in chunks(r.y0..r.y1, row_bytes, BOUNCE_BYTES).enumerate() {
            let n = pack_be(self.fb, (WIDTH, HEIGHT), r.x0..r.x1, rows, (0, 0), self.bounce);
            let addr = if i == 0 { RAMWR } else { RAMWRC };
            self.spi
                .half_duplex_write_async(
                    DataMode::Quad,
                    Command::_8Bit(OP_PIXELS_QUAD, DataMode::Single),
                    Address::_24Bit(addr, DataMode::Single),
                    0,
                    &self.bounce[..n],
                )
                .await?;
            self.stats.bytes += n as u32;
        }
        Ok(())
    }
}

impl Panel for Co5300Panel<'_> {
    type Stats = PushStats;

    fn back_pixels(&mut self) -> &mut [u16] {
        self.fb
    }

    async fn present(&mut self, dirty: &[Rect]) {
        for r in dirty {
            let r = even_aligned(r.intersect(&SCREEN), SCREEN);
            if r.is_empty() {
                continue;
            }
            let started = Instant::now();
            self.push(r).await.expect("CO5300 pixel write");
            self.stats.pushes += 1;
            self.stats.slowest_us = self.stats.slowest_us.max(started.elapsed().as_micros() as u32);
        }
    }

    async fn set_brightness(&mut self, pct: u8) {
        let level = (pct.min(100) as u32 * 255 / 100) as u8;
        self.command(BRIGHTNESS, &[level]).await.expect("CO5300 brightness");
    }

    fn stats_since_last(&mut self) -> PushStats {
        core::mem::take(&mut self.stats)
    }
}
