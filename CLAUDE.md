# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

Round car gauges (oil temp, boost, coolant, tach, intake air temp) in Rust for two Waveshare
ESP32-S3 boards: the 480×480 LCD-2.1 and the 466×466 AMOLED-1.75. `README.md` has the wiring, CAN
frame table, sensor math and per-board design notes; read it before touching hardware-facing code.

## Two Cargo workspaces

- **Root** (`gauge-core`, `sim`): host builds on the stable toolchain.
- **`firmware/`** (`common`, `boards/*`): its own workspace on the `esp` (Xtensa) toolchain, set
  by `firmware/rust-toolchain.toml`. The root workspace excludes it.

## Commands

Host (from the repo root):

```sh
cargo test -p gauge-core                                  # all core tests
cargo test -p gauge-core app::tests::tap_opens_menu       # one test (name filter)
GAUGE_PANEL_SIZE=466x466 cargo test -p gauge-core         # tests at the 1.75" panel size
cargo run -p sim                                          # PNGs into sim/out/<w>x<h>/
cargo run -p sim -- sweep                                 # plus every frame of a demo sweep
```

Layout tests (text collisions, scaling) depend on the panel size gauge-core is built for, so
after layout or font changes run the tests at both 480x480 (the default) and 466x466.

Firmware: always build **from a board's folder**, after sourcing the Xtensa environment:

```sh
. ~/export-esp.sh
cd firmware/boards/amoled-1-75      # or firmware/boards/lcd-2-1
cargo build --release               # compile check, no board needed
cargo clippy --release
cargo run --release                 # flash (QIO 80 MHz) and open the serial monitor
cargo run --release --features test-pattern   # also: boot-demo, scroll-bench
```

Each board's `.cargo/config.toml` sets the target, flash flags, its own `target/` dir and
`GAUGE_PANEL_SIZE` (with `force = true`). Building from `firmware/` or the wrong folder trips the
board's compile-time size assert in `main.rs`. The firmware crates have `test = false`: nothing
runs tests on the device.

**Formatting:** there is no `rustfmt.toml`, and the code is not rustfmt-formatted (lines run past
100 columns). Running `cargo fmt` rewrites hundreds of hunks, so don't run it. Match the
surrounding style by hand.

## Architecture

Three layers, with logic pushed as far down as it can go so it is host-testable:

1. **`gauge-core`** (`no_std` + `alloc`): everything without hardware, including sensor math
   (`sensor.rs`), CAN frame decoding (`can.rs`), gauge specs and color zones (`gauges.rs`), the
   SDF renderer, the menu, the `App` state machine, the pixel-shift schedule, touch gesture
   detection, and even chip-specific frame parsing (`cst9217.rs`). Put new decode or parse logic
   here, not in the firmware, so it gets unit tests.
2. **`firmware/common`** (`gauge-firmware`): chip drivers, the embassy tasks, the settings store,
   and the shared frame loop `gauge_loop::run`. Boards plug into it through three traits: `Panel`
   (`panel.rs`), `TouchController` (`touch.rs`) and `SensorSource` (`sensors.rs`).
3. **`firmware/boards/<board>`**: pins, power-up order, panel init tables, and small `#[task]`
   wrappers around the shared loops (embassy tasks can't be generic). Adding a board shouldn't
   change another board's folder; the README's "Adding a board" section has the steps.

### Data flow at runtime

- The sensor task (ADC) and CAN task each write their fields into `sensors::READINGS`, a
  `critical_section::Mutex<Cell<Readings>>`. A `None` field means no valid reading, either from a
  fault or a CAN timeout, and the gauge then shows `- -`.
- The touch task turns controller samples into `Gesture`s on the `touch::GESTURES` channel.
- `gauge_loop::run` ticks at 30 fps. Each tick it drains gestures into
  `App::press/drag/long_press/tap/release`, calls
  `App::frame(now, &readings, &mut renderer, &mut canvas)`, which returns dirty `Rects`, and
  hands those to `Panel::present`. A setting change (`saved::Setting`: the active or hot swap
  gauge, or SHIFT SHOW) returned by `App::tap` is persisted with `Settings::save`. Only a tap on
  a gauge page's `SELECT` or on SHIFT SHOW's value returns one; leaving a page or the menu
  timing out saves nothing. A double tap that swaps to the hot swap gauge is handled inside
  `App` and saves nothing. A full redraw is a dirty list of exactly `[SCREEN]`; `gauge_loop`
  resets its ticker after one, so test for exactly that rather than `bounds() == SCREEN`.
- `App::frame` also advances the menu's snap animation (`Menu::tick`), so a list slides into the
  selector over `menu::SLIDE_MS` whether or not gestures arrive. The same tick scrolls a value
  too long for its space, from its start each time an option settles or a page comes back.
- `App::frame` feeds the RPM to the shift light (`shift::ShiftLight`) every frame, menu open or
  not: on the tach, the value it shows (demo sweep included); on other gauges, `readings.rpm`.
  `ShiftLight::dots` turns that into the six shift dots' colors, which `App` puts in the
  renderer's `View` where SHIFT SHOW applies (`None` elsewhere, all dim under the menu).
- Boost is computed, not received: `Readings::boost_psi()` = MAP − baro. Either one missing
  means no reading.

### Panel size is a compile-time constant

`gauge-core/build.rs` reads `GAUGE_PANEL_SIZE` (default `480x480`) and generates `WIDTH`/`HEIGHT`.
It also rasterizes Science Gothic into 4-bit glyph atlases at that size. All layout lengths are
written at the 480 px design size and scaled with `px()` / `px_i()` (`gauge-core/src/lib.rs`).
Never hard-code pixel positions. A bad `GAUGE_PANEL_SIZE` value is a build error by design. For
rust-analyzer, open a board folder rather than `firmware/`, so gauge-core builds at that board's
size.

### Rendering invariants

- `Renderer` draws each gauge's static face once into a PSRAM buffer, then each frame
  recomposes only the regions whose segments, shift dots, readout or badge changed (face, lit
  track cut out, lit blocks, dots, readout, badge). A test requires that incremental updates
  produce exactly the same pixels as a full redraw. Keep that true, and call
  `Renderer::invalidate()` whenever something else draws over the screen (the menu does).
- The readout updates at most every `READOUT_INTERVAL_MS` (100 ms), but a fault shows immediately.
- The shift dots are drawn over the face, not into it; a dot change returns only the changed
  dots' rects. `NAME_BASELINE` is set so the widest name (INTAKE AIR) clears them, and a test
  checks every name, tick number and segment at the panel size; rerun it at both sizes after
  moving any of them.
- When the menu opens it snapshots the dimmed gauge, with the header's line drawn over it,
  into `App`'s `backdrop`. The selector is not in the snapshot: its length follows each page's
  longest label, so `Menu::draw` draws it into every dirty rect. Scroll frames restore from
  that snapshot only where labels and the value were and are (only the value's, when just the
  value scrolls), then redraw the selector and the labels (black where they cross the
  selector). A page change also redraws the old and new
  selectors' area. If the gauge on screen changes while the menu stays open, or a SHIFT SHOW
  step puts the dots on it or takes them off, the snapshot is retaken (a full redraw).

### Things that are deliberate on the ESP32-S3

- Large buffers (framebuffers, face, backdrop) live in PSRAM via `psram::alloc_pixels`. Ordinary
  heap allocations go to internal RAM first, because atomics don't work in PSRAM.
- Flash and PSRAM share a bus. Slow flash reads or any flash write can starve display DMA, which
  is why the boards flash at QIO 80 MHz and settings are an append-only 4-byte record log
  (`settings.rs`, with the record format in gauge-core's `saved.rs`) using esp-storage's NOR
  calls rather than plain `write`.
- `esp-println` is built without its `critical-section` feature (see `firmware/Cargo.toml`), so
  logging doesn't hold interrupts off and delay the RGB panel's vsync handling. Don't re-enable it.
- The CAN controller runs listen-only and must never transmit on the car's bus.
- The 1.75" builds with 64-byte data cache lines (its `.cargo/config.toml`), for PSRAM speed. It
  never DMAs from PSRAM; the 2.1" does (its framebuffers), so it keeps esp-hal's 32 bytes.

### Adding a gauge

Several places enumerate gauges together: `GaugeKind` (including `ALL` and the stable
`to_u8`/`from_u8` codes persisted in flash; never renumber those) and its `GaugeSpec` in
`gauges.rs`, the gauge pages' rows (`ACTIVE_GAUGES`, `HOT_SWAP_GAUGES`) and `gauge_name` in
`menu.rs`, a `Readings` field and `Readings::get` in `app.rs`, the task that fills that field, and
the scenarios in `sim/src/main.rs`.

### Implementation planning
- These gauges are designed for use in a USDM 2016 Mazda MX-5 Miata, commonly known as an ND1,
  with a six speed manual transmission. The ND series (4th generation Miata) are all very
  similar, so some CAN data will overlap between ND1, ND2, and ND3 cars.
- When adding or modifying a gauge using CAN inputs, start by referencing the following resources,
  then search for any other relevant CAN information you need. Try to verify the information from
  multiple sources if possible, and ask if unsure about any details.
  - https://github.com/takakka/CAN_DBC_MAZDA_MX-5_2015
  - https://github.com/gitgc/mx5-miata-nd2-obd-can
  - https://github.com/berumiya/CAN_DBC_6thGenMazda
  - https://github.com/Ban-Hammer/MazdaESP-eedometer