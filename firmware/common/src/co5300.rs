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
//! Pixels are packed (and byte-swapped) into one half of a buffer in internal
//! RAM, which the SPI DMA reads directly, while the other half goes out: the
//! CPU packs each chunk as the DMA sends the one before it. Command parameters
//! are staged in a small internal-RAM buffer of their own: the DMA can't read
//! flash, where constant parameters live.
//!
//! **Tearing.** An update starts on a rising edge of the panel's
//! tearing-effect (TE) output, the start of its blanking: small updates then
//! finish long before the scan reaches them, and never tear. An update that
//! takes longer than a refresh (a gauge switch, the menu, a pixel shift move)
//! can tear for one refresh; those change much of the picture anyway. If TE
//! doesn't arrive within [`TE_TIMEOUT`], the update goes out anyway, so a dead
//! TE line can't freeze the screen; [`PushStats`] counts those misses.
//!
//! **Pixel shift.** With [`Co5300Panel::enable_pixel_shift`], the picture is
//! moved by the [`PixelShift`] offset against burn-in. When the offset
//! changes, the next update sends the whole frame at the new offset, with the
//! uncovered edge strips black. The framebuffer itself never moves.

use core::{alloc::Layout, fmt, ops::Range};

use allocator_api2::alloc::Allocator;
use embassy_futures::join::join;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::{
    Async,
    gpio::{Input, Output},
    spi::{
        Error,
        master::{Address, Command, DataMode, SpiDma},
    },
};
use gauge_core::{
    HEIGHT, WIDTH,
    geom::{Rect, SCREEN},
    pixel_shift::PixelShift,
    window::{chunks, even_aligned, pack_be},
};
use log::info;

use crate::{
    panel::{Panel, Step},
    psram,
};

/// Size of each half of the internal-RAM buffer pixels are packed into, and
/// so the largest single pixel transfer. Must hold at least one full row.
pub const BOUNCE_BYTES: usize = 8192;
const _: () = assert!(WIDTH * 2 <= BOUNCE_BYTES, "a full row must fit in half the bounce buffer");
/// Room for the longest command's parameters.
const PARAM_BYTES: usize = 16;

const _: () = assert!(
    WIDTH.is_multiple_of(2) && HEIGHT.is_multiple_of(2),
    "CO5300 windows have even edges, so the panel size must be even"
);

/// How long to wait for the TE edge before updating anyway. The panel
/// refreshes about every 16.7 ms.
pub const TE_TIMEOUT: Duration = Duration::from_millis(25);

const OP_COMMAND: u16 = 0x02;
const OP_PIXELS_QUAD: u16 = 0x32;
const RAMWR: u32 = 0x2C << 8;
const RAMWRC: u32 = 0x3C << 8;
const CASET: u8 = 0x2A;
const RASET: u8 = 0x2B;
const BRIGHTNESS: u8 = 0x51;

/// Pixel updates since the last [`Panel::stats_since_last`].
#[derive(Clone, Copy, Debug, Default)]
pub struct PushStats {
    /// Windows sent.
    pub pushes: u32,
    pub bytes: u32,
    /// The slowest update: every window of one [`Panel::present`], from the TE
    /// edge (or giving up on it) to the last pixel.
    pub slowest_update_us: u32,
    /// The longest wait for the TE edge.
    pub longest_te_wait_us: u32,
    /// Updates sent without seeing the TE edge within [`TE_TIMEOUT`].
    pub te_misses: u32,
}

impl fmt::Display for PushStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} pushes, {} KB, slowest update {} us, longest TE wait {} us, {} TE misses",
            self.pushes,
            self.bytes / 1024,
            self.slowest_update_us,
            self.longest_te_wait_us,
            self.te_misses
        )
    }
}

pub struct Co5300Panel<'d> {
    spi: SpiDma<'d, Async>,
    /// Held high for the panel's whole life: dropping it could release the
    /// line and reset the panel.
    #[allow(dead_code, reason = "kept only so the reset line stays driven high")]
    reset: Output<'d>,
    /// The panel's tearing-effect output: rises when blanking starts.
    te: Input<'d>,
    /// Where the visible area starts in the controller's memory (columns, rows).
    gap: (u16, u16),
    fb: &'static mut [u16],
    /// Two halves in internal RAM, which the SPI DMA reads directly: one is
    /// packed while the other goes out.
    bounce: [&'static mut [u8]; 2],
    /// Command parameters, staged in internal RAM for the DMA.
    params: &'static mut [u8],
    stats: PushStats,
    shift: Option<PixelShift>,
    /// The offset the picture on the panel was sent at; `None` when unknown,
    /// which makes the next update send the whole frame.
    shown: Option<(i32, i32)>,
}

impl<'d> Co5300Panel<'d> {
    /// Resets the panel (`reset` is active low and should start high) and runs
    /// `init`. The panel shows whatever its memory holds once `init` turns the
    /// display on, so `init` should leave the brightness at zero until the
    /// first frame is presented.
    pub async fn new(
        spi: SpiDma<'d, Async>,
        mut reset: Output<'d>,
        te: Input<'d>,
        gap: (u16, u16),
        init: &[Step],
    ) -> Result<Self, Error> {
        reset.set_low();
        Timer::after_millis(10).await;
        reset.set_high();
        Timer::after_millis(150).await;

        // One allocation, so both halves start 4-byte aligned, as packing two
        // pixels at a time needs.
        let bytes = 2 * BOUNCE_BYTES + PARAM_BYTES;
        let layout = Layout::from_size_align(bytes, 4).expect("bounce layout");
        let buf = esp_alloc::InternalMemory.allocate(layout).expect("internal RAM for the panel's bounce buffer");
        // SAFETY: freshly allocated, never freed.
        let buf = unsafe { core::slice::from_raw_parts_mut(buf.as_ptr().cast::<u8>(), bytes) };
        let (a, rest) = buf.split_at_mut(BOUNCE_BYTES);
        let (b, params) = rest.split_at_mut(BOUNCE_BYTES);

        let mut panel = Self {
            spi,
            reset,
            te,
            gap,
            fb: psram::alloc_pixels(),
            bounce: [a, b],
            params,
            stats: PushStats::default(),
            shift: None,
            shown: Some((0, 0)),
        };
        for step in init {
            match *step {
                Step::Cmd(cmd, params) => panel.command(cmd, params).await?,
                Step::DelayMs(ms) => Timer::after_millis(ms).await,
            }
        }
        Ok(panel)
    }

    /// Moves the picture along `shift`'s schedule from the next update on. The
    /// test pattern leaves this off, so its alignment marks stay put.
    pub fn enable_pixel_shift(&mut self, shift: PixelShift) {
        self.shift = Some(shift);
        self.shown = None;
    }

    async fn command(&mut self, cmd: u8, params: &[u8]) -> Result<(), Error> {
        command(&mut self.spi, self.params, cmd, params).await
    }

    /// Sends panel windows `windows` (even-aligned, inside the screen) from the
    /// framebuffer, moved by `offset`, a chunk at a time: each chunk is packed
    /// into one half of the bounce buffer while the chunk before it goes out
    /// from the other, across windows too.
    async fn send(&mut self, windows: impl Iterator<Item = Rect>, offset: (i32, i32)) -> Result<(), Error> {
        let Self { spi, gap, fb, bounce, params, stats, .. } = self;
        let [a, b] = bounce;
        let (mut ready, mut spare) = (&mut a[..], &mut b[..]);
        let fb: &[u16] = fb;
        // Every chunk of every window, in order: its window, whether it's the
        // window's first, and its rows.
        let mut jobs = windows.flat_map(|w| {
            chunks(w.y0..w.y1, w.width() as usize * 2, BOUNCE_BYTES).enumerate().map(move |(i, rows)| (w, i == 0, rows))
        });
        let pack = |job: &(Rect, bool, Range<i32>), out: &mut [u8]| {
            pack_be(fb, (WIDTH, HEIGHT), job.0.x0..job.0.x1, job.2.clone(), offset, out)
        };

        let Some(mut job) = jobs.next() else { return Ok(()) };
        let mut n = pack(&job, ready);
        loop {
            let (w, first) = (job.0, job.1);
            if first {
                // Nothing is going out now, and the parameters have a buffer of
                // their own, so the next chunk can wait packed.
                command(spi, params, CASET, &span(w.x0, w.x1, gap.0)).await?;
                command(spi, params, RASET, &span(w.y0, w.y1, gap.1)).await?;
            }
            let next = jobs.next();
            let write = spi.half_duplex_write_async(
                DataMode::Quad,
                Command::_8Bit(OP_PIXELS_QUAD, DataMode::Single),
                Address::_24Bit(if first { RAMWR } else { RAMWRC }, DataMode::Single),
                0,
                &ready[..n],
            );
            // The write starts its DMA before it first waits, and `join` polls
            // it first, so the next chunk is packed while this one goes out.
            let (sent, packed) = join(write, async { next.as_ref().map(|j| pack(j, &mut *spare)) }).await;
            sent?;
            stats.bytes += n as u32;
            let (Some(j), Some(m)) = (next, packed) else { return Ok(()) };
            core::mem::swap(&mut ready, &mut spare);
            (job, n) = (j, m);
        }
    }
}

/// Sends `cmd` with `params`, copied into `staging` first: constant ones (an
/// init table) live in flash, which the SPI DMA can't read, and without a copy
/// buffer esp-hal rejects them.
async fn command(spi: &mut SpiDma<'_, Async>, staging: &mut [u8], cmd: u8, params: &[u8]) -> Result<(), Error> {
    let n = params.len();
    assert!(n <= staging.len(), "CO5300 command 0x{cmd:02X} has more than {PARAM_BYTES} parameter bytes");
    staging[..n].copy_from_slice(params);
    spi.half_duplex_write_async(
        DataMode::Single,
        Command::_8Bit(OP_COMMAND, DataMode::Single),
        Address::_24Bit((cmd as u32) << 8, DataMode::Single),
        0,
        &staging[..n],
    )
    .await
}

/// CASET/RASET parameters for columns or rows `start..end`, `gap` into the
/// controller's memory.
fn span(start: i32, end: i32, gap: u16) -> [u8; 4] {
    let [a, b] = (start as u16 + gap).to_be_bytes();
    let [c, d] = ((end - 1) as u16 + gap).to_be_bytes();
    [a, b, c, d]
}

impl Panel for Co5300Panel<'_> {
    type Stats = PushStats;

    fn back_pixels(&mut self) -> &mut [u16] {
        self.fb
    }

    async fn present(&mut self, dirty: &[Rect]) {
        let offset = self.shift.map_or((0, 0), |s| s.offset(Instant::now().as_millis()));
        let moved = self.shown != Some(offset);
        // What to send, in panel space: the whole screen when the picture
        // moves; otherwise each dirty rect moved by the offset, rounded out to
        // even edges and clipped to the screen.
        let whole = [SCREEN];
        let windows = (if moved { &whole[..] } else { dirty })
            .iter()
            .map(move |r| if moved { *r } else { even_aligned(r.intersect(&SCREEN).offset(offset.0, offset.1), SCREEN) })
            .filter(|w| !w.is_empty());
        let count = windows.clone().count();
        if count == 0 {
            // Nothing to send: leave the bus (and the TE wait) alone.
            return;
        }

        let waiting = Instant::now();
        if with_timeout(TE_TIMEOUT, self.te.wait_for_rising_edge()).await.is_err() {
            self.stats.te_misses += 1;
        }
        let sending = Instant::now();
        self.stats.longest_te_wait_us = self.stats.longest_te_wait_us.max((sending - waiting).as_micros() as u32);

        self.send(windows, offset).await.expect("CO5300 pixel write");
        let us = sending.elapsed().as_micros();
        self.stats.pushes += count as u32;
        self.stats.slowest_update_us = self.stats.slowest_update_us.max(us as u32);
        if moved {
            self.shown = Some(offset);
            info!("pixel shift: picture at ({}, {})", offset.0, offset.1);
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
