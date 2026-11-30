//! The RGB panel: two 480×480 RGB565 framebuffers in PSRAM, one streamed to
//! the panel continuously by the LCD_CAM peripheral in DPI mode while the CPU
//! draws the next frame into the other.
//!
//! Each framebuffer has a circular DMA descriptor chain (last descriptor
//! pointing back to the first), adapted from esp-hal's `touch_paint` example.
//! The CPU draws through the data cache, so changed rows are written back to
//! PSRAM before the DMA is pointed at them.
//!
//! **Double buffering.** Drawing straight into the buffer being scanned out
//! tears: if the scan passes the readout while its digits are being redrawn,
//! the panel shows a half-drawn number for a frame. So the CPU draws into the
//! back buffer, and [`Display::present`] asks [`vsync_handler`] to switch the
//! DMA to it in the next vertical blanking interval. It then copies the
//! changed area into the other buffer, so both always hold the latest frame
//! and the renderer can keep drawing only what changed.
//!
//! **Re-alignment.** The LCD keeps clocking pixels out whether or not the DMA
//! has delivered them, so any time PSRAM can't keep up the stream falls behind
//! the panel and the picture slides sideways, permanently. Starting the stream
//! can do the same: esp-hal starts the DMA before it clears the LCD's FIFO,
//! which throws away pixels already queued. So, like ESP-IDF's RGB panel
//! driver, [`vsync_handler`] restarts the DMA from the top of the front buffer
//! at the start of every frame. A hiccup then lasts at most one frame.
//!
//! **Keeping hiccups rare.** Flash and PSRAM share one bus, so every cache
//! miss to flash (code, fonts) holds the DMA off PSRAM until it completes.
//! With the flash in DIO mode at 40 MHz (espflash's default) that is long
//! enough to empty the LCD's FIFO, and about one frame in 15 came out shifted
//! while the gauge was animating. Flashing with QIO at 80 MHz (see
//! `.cargo/config.toml`) brought that to none in thousands of frames.
//! Anything that keeps interrupts off for long (a flash write, a blocking log
//! print) can delay [`vsync_handler`] into the visible part of a frame, which
//! also spoils it. [`StreamStats`] counts late frames so all this can be
//! checked from the log.

use core::{
    alloc::Layout,
    sync::atomic::{AtomicU32, Ordering},
};

use allocator_api2::alloc::Allocator;
use embassy_time::{Duration, Instant, Timer};
use esp_alloc::DmaCompatibleExternalMemory;
use esp_hal::{
    Blocking,
    dma::{
        BurstConfig,
        DmaDescriptor,
        DmaTxBuffer,
        ExternalBurstConfig,
        InternalBurstConfig,
        Owner,
        Preparation,
        aligned::DmaAlignedMut,
    },
    gpio::Level,
    handler,
    interrupt::Priority,
    lcd_cam::lcd::{
        ClockMode,
        Phase,
        Polarity,
        dpi::{Config, Dpi, DpiTransfer, Format, FrameTiming},
    },
    peripherals::{DMA, LCD_CAM},
    ram,
    time::Rate,
};
use gauge_core::{HEIGHT, WIDTH, geom::Rect};

const ROW_BYTES: usize = WIDTH * 2;
const FB_BYTES: usize = ROW_BYTES * HEIGHT;
/// The largest multiple of 64 bytes that fits in one descriptor. A descriptor
/// boundary must not split a 64-byte PSRAM burst.
const CHUNK: usize = 4032;
const CHUNKS: usize = FB_BYTES.div_ceil(CHUNK);

const _: () = assert!(ROW_BYTES.is_multiple_of(64), "rows must be whole cache lines for writeback");

/// The GDMA channel that feeds LCD_CAM. Must match the channel passed to
/// `Dpi::new` in `main`.
const DMA_CHANNEL: usize = 0;

/// First descriptor of the front buffer's chain, which [`vsync_handler`]
/// restarts the DMA from. Zero until the stream starts.
static HEAD: AtomicU32 = AtomicU32::new(0);
/// First descriptor of a finished back buffer waiting to be shown, or zero.
/// [`vsync_handler`] moves it to [`HEAD`] and clears it.
static PENDING: AtomicU32 = AtomicU32::new(0);

/// The descriptor the DMA reports when a frame ends on time. It has wrapped
/// round to the start of the framebuffer and reads descriptors a little ahead
/// of the data. Measured on the board: with the CPU idle every frame ends here.
/// Anything else means the LCD ran dry during the frame and that frame was
/// drawn shifted.
const ON_TIME_END_DESC: u32 = 2;

/// Frames started, and frames that ended late, counted by [`vsync_handler`].
static FRAMES: AtomicU32 = AtomicU32::new(0);
static LATE_FRAMES: AtomicU32 = AtomicU32::new(0);

/// Display stream counters.
#[derive(Clone, Copy, Debug, Default)]
pub struct StreamStats {
    pub frames: u32,
    /// Frames during which the DMA fell behind the panel.
    pub late: u32,
}

impl StreamStats {
    pub fn now() -> Self {
        Self { frames: FRAMES.load(Ordering::Relaxed), late: LATE_FRAMES.load(Ordering::Relaxed) }
    }

    /// Counts accumulated since `earlier`.
    pub fn since(self, earlier: Self) -> Self {
        Self { frames: self.frames.wrapping_sub(earlier.frames), late: self.late.wrapping_sub(earlier.late) }
    }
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

pub struct Display {
    /// The running DMA transfer. It owns framebuffer A.
    transfer: DpiTransfer<'static, CircularFrameBuf, Blocking>,
    /// Framebuffer B.
    b: CircularFrameBuf,
    /// Whether the panel is showing B (otherwise A).
    showing_b: bool,
}

impl Display {
    /// Allocates two black framebuffers in PSRAM and starts streaming one.
    ///
    /// [`vsync_handler`] must already be bound to the LCD_CAM interrupt
    /// (`LcdCam::set_interrupt_handler`).
    pub fn new(dpi: Dpi<'static, Blocking>) -> Self {
        let a = CircularFrameBuf::new(esp_hal::dma_descriptors_impl!(FB_BYTES, CHUNK), allocate_framebuffer());
        let mut b = CircularFrameBuf::new(esp_hal::dma_descriptors_impl!(FB_BYTES, CHUNK), allocate_framebuffer());
        // `send` writes A back from the cache; B has to be done here.
        b.buffer.writeback();
        HEAD.store(a.head(), Ordering::Relaxed);
        let transfer = dpi.send(true, a).map_err(|e| e.0).expect("start DPI transfer");
        let lcd = LCD_CAM::regs();
        lcd.lc_dma_int_clr().write(|w| w.lcd_vsync_int_clr().set_bit());
        lcd.lc_dma_int_ena().modify(|_, w| w.lcd_vsync_int_ena().set_bit());
        Self { transfer, b, showing_b: false }
    }

    /// The framebuffer being shown and the one being drawn.
    fn front_back(&mut self) -> (&mut CircularFrameBuf, &mut CircularFrameBuf) {
        let a: &mut CircularFrameBuf = &mut self.transfer;
        if self.showing_b { (&mut self.b, a) } else { (a, &mut self.b) }
    }

    /// The back buffer as RGB565 pixels, row-major. It always holds the
    /// frame on screen, so only changes need drawing.
    pub fn back_pixels(&mut self) -> &mut [u16] {
        let bytes: &mut [u8] = &mut self.front_back().1.buffer;
        // SAFETY: the buffer is 64-byte aligned and an even number of bytes long.
        unsafe { core::slice::from_raw_parts_mut(bytes.as_mut_ptr().cast::<u16>(), bytes.len() / 2) }
    }

    /// Shows the back buffer from the next frame on. `dirty` is what changed
    /// since the last call; nothing happens if it is empty.
    pub async fn present(&mut self, dirty: &[Rect]) {
        let mut rects = dirty.iter().map(|r| r.intersect(&gauge_core::geom::SCREEN)).filter(|r| !r.is_empty());
        if rects.clone().next().is_none() {
            return;
        }
        let (_, back) = self.front_back();
        for r in rects.clone() {
            back.writeback_rows(r);
        }
        PENDING.store(back.head(), Ordering::Release);

        // The swap happens at the next vertical sync, within one frame
        // (about 17 ms).
        let asked = Instant::now();
        let mut warned = false;
        while PENDING.load(Ordering::Acquire) != 0 {
            Timer::after(Duration::from_millis(1)).await;
            if !warned && asked.elapsed() > Duration::from_millis(100) {
                log::warn!("display: buffer swap is taking over 100 ms");
                warned = true;
            }
        }
        self.showing_b = !self.showing_b;

        // Bring the new back buffer (the old front) up to date.
        let (front, back) = self.front_back();
        for r in rects.by_ref() {
            let (x0, x1) = (r.x0 as usize * 2, r.x1 as usize * 2);
            for y in r.y0 as usize..r.y1 as usize {
                let row = y * ROW_BYTES;
                back.buffer[row + x0..row + x1].copy_from_slice(&front.buffer[row + x0..row + x1]);
            }
            back.writeback_rows(r);
        }
    }
}

/// LCD_CAM interrupt, at the start of each frame: switches to a newly
/// presented buffer if there is one, and restarts the DMA from the first
/// descriptor of the buffer being shown so the frame begins with its first
/// pixel.
///
/// The order matters: halt and reset the DMA channel first, then empty the
/// LCD FIFO (dropping anything the DMA queued), then restart the DMA. The
/// vertical sync and back porch (11 lines, about 380 us) give it time to
/// refill the FIFO before the first visible line.
///
/// Kept in RAM, calling nothing in flash, so a cache miss to flash can't
/// delay it.
#[handler(priority = Priority::Priority3)]
#[ram]
pub fn vsync_handler() {
    let lcd = LCD_CAM::regs();
    if lcd.lc_dma_int_st().read().lcd_vsync_int_st().bit_is_clear() {
        return;
    }
    lcd.lc_dma_int_clr().write(|w| w.lcd_vsync_int_clr().set_bit());
    let mut head = HEAD.load(Ordering::Relaxed);
    if head == 0 {
        return;
    }
    let ch = DMA::regs().ch(DMA_CHANNEL);

    let end_desc = ch.out_dscr().read().outlink_dscr().bits().wrapping_sub(head) / size_of::<DmaDescriptor>() as u32;
    if end_desc != ON_TIME_END_DESC {
        LATE_FRAMES.fetch_add(1, Ordering::Relaxed);
    }
    FRAMES.fetch_add(1, Ordering::Relaxed);

    let next = PENDING.load(Ordering::Acquire);
    if next != 0 {
        head = next;
        HEAD.store(head, Ordering::Relaxed);
    }

    ch.out_link().modify(|_, w| w.outlink_stop().set_bit());
    ch.out_conf0().modify(|_, w| w.out_rst().set_bit());
    ch.out_conf0().modify(|_, w| w.out_rst().clear_bit());
    lcd.lcd_misc().modify(|_, w| w.lcd_afifo_reset().set_bit());
    // SAFETY: `head` is the first descriptor of one of the two chains built in
    // `Display::new`, which live for the rest of the program.
    ch.out_link().modify(|_, w| unsafe { w.outlink_addr().bits(head) });
    ch.out_link().modify(|_, w| w.outlink_start().set_bit());

    if next != 0 {
        // Only now is the old front buffer free to draw into.
        PENDING.store(0, Ordering::Release);
    }
}

fn allocate_framebuffer() -> DmaAlignedMut<'static, [u8]> {
    let layout = Layout::from_size_align(FB_BYTES, 64).expect("framebuffer layout");
    let mut allocation =
        DmaCompatibleExternalMemory.allocate_zeroed(layout).expect("PSRAM framebuffer allocation failed");
    // SAFETY: the allocation is never freed, so it lives for 'static.
    DmaAlignedMut::new(unsafe { allocation.as_mut() }).expect("framebuffer alignment")
}

/// A framebuffer with a descriptor chain whose last descriptor points back to
/// the first, so the DMA loops over the frame forever.
pub struct CircularFrameBuf {
    descriptors: DmaAlignedMut<'static, [DmaDescriptor]>,
    buffer: DmaAlignedMut<'static, [u8]>,
}

impl CircularFrameBuf {
    fn new(mut descriptors: DmaAlignedMut<'static, [DmaDescriptor]>, mut buffer: DmaAlignedMut<'static, [u8]>) -> Self {
        assert_eq!(descriptors.len(), CHUNKS);
        let base = buffer.as_mut_ptr();
        let first = descriptors.as_mut_ptr();
        for (i, d) in descriptors.iter_mut().enumerate() {
            let len = (FB_BYTES - i * CHUNK).min(CHUNK);
            d.set_size(len);
            d.set_length(len);
            d.set_owner(Owner::Dma);
            d.set_suc_eof(false);
            d.buffer = base.wrapping_add(i * CHUNK);
            d.next = first.wrapping_add((i + 1) % CHUNKS);
        }
        Self { descriptors, buffer }
    }

    /// Address of the first descriptor, as the DMA wants it.
    fn head(&self) -> u32 {
        self.descriptors.as_ptr() as u32
    }

    /// Writes the rows covered by `rect` back from the cache to PSRAM.
    fn writeback_rows(&mut self, rect: Rect) {
        let rows = &mut self.buffer[rect.y0 as usize * ROW_BYTES..rect.y1 as usize * ROW_BYTES];
        DmaAlignedMut::new(rows).expect("row-aligned writeback").writeback();
    }
}

unsafe impl DmaTxBuffer for CircularFrameBuf {
    type View = Self;
    type Final = Self;

    fn prepare(&mut self) -> Preparation {
        self.descriptors.writeback();
        self.buffer.writeback();
        Preparation {
            start: self.descriptors.as_mut_ptr(),
            accesses_psram: true,
            burst_transfer: BurstConfig {
                external_memory: ExternalBurstConfig::Size64,
                internal_memory: InternalBurstConfig::Enabled,
            },
            // The descriptors are reused every frame, so the DMA must not
            // insist on owning them.
            check_owner: Some(false),
            auto_write_back: false,
        }
    }

    fn into_view(self) -> Self::View {
        self
    }

    fn from_view(view: Self::View) -> Self::Final {
        view
    }
}

impl core::ops::Deref for CircularFrameBuf {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.buffer
    }
}
