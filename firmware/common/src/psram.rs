//! Large buffers in PSRAM.

use core::alloc::Layout;

use allocator_api2::alloc::Allocator;
use gauge_core::{HEIGHT, WIDTH};

/// A zeroed full-screen RGB565 buffer in PSRAM that lives for the rest of the
/// program.
pub fn alloc_pixels() -> &'static mut [u16] {
    let layout = Layout::array::<u16>(WIDTH * HEIGHT).expect("pixel buffer layout");
    let ptr = esp_alloc::ExternalMemory.allocate_zeroed(layout).expect("PSRAM pixel buffer allocation failed");
    // SAFETY: freshly allocated, zeroed, never freed.
    unsafe { core::slice::from_raw_parts_mut(ptr.as_ptr().cast::<u16>(), WIDTH * HEIGHT) }
}
