# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

Round car gauges (oil temp, boost, coolant, tach, intake air temp, mixture) in Rust for two
Waveshare ESP32-S3 boards: the 480×480 LCD-2.1 and the 466×466 AMOLED-1.75. A third board, the
**hub** (a KLAYERS clone of Waveshare's ESP32-C6-Zero-B), sits between the car's CAN bus and the
displays: it forwards the car frames the gauges use onto its own display bus, reads the oil
temperature probe, and polls the engine computer for the mixture (OBD-II PID 0x34) while a
display shows that gauge. `README.md` has the wiring, the frame tables, the transmit rules,
sensor math, per-board design notes and bench testing; read it before touching hardware-facing
code.

## Two Cargo workspaces

- **Root** (`gauge-core`, `sim`): host builds on the stable toolchain.
- **`firmware/`** (`common`, `boards/*`, `hub`): its own workspace on the `esp` toolchain, set
  by `firmware/rust-toolchain.toml`. The root workspace excludes it. The boards build for Xtensa
  (`xtensa-esp32s3-none-elf`). The hub builds for RISC-V (`riscv32imac-unknown-none-elf`, set in
  `firmware/hub/.cargo/config.toml`, whose target `rustflags` replace the shared Xtensa-only
  `-nostartfiles`); it depends on gauge-core and the esp crates with `esp32c6` features, not on
  `common`, and leaves `GAUGE_PANEL_SIZE` unset.

## Commands

Host (from the repo root):

```sh
cargo test -p gauge-core                                  # all core tests
cargo test -p gauge-core app::tests::tap_opens_menu       # one test (name filter)
GAUGE_PANEL_SIZE=466x466 cargo test -p gauge-core         # tests at the 1.75" panel size
cargo run -p sim                                          # PNGs into sim/out/<w>x<h>/; its 480x480 screens.png is docs/screens.png
cargo run -p sim -- sweep                                 # plus every frame of a demo sweep
python3 -m unittest discover -s tools/bench               # bench scripts' frame layouts (no python-can needed)
```

Layout tests (text collisions, scaling) depend on the panel size gauge-core is built for, so
after layout or font changes run the tests at both 480x480 (the default) and 466x466.

Firmware: always build **from the crate's own folder** (a board's, or `firmware/hub`), after
sourcing the Xtensa environment:

```sh
. ~/export-esp.sh
cd firmware/boards/amoled-1-75      # or firmware/boards/lcd-2-1, or firmware/hub
cargo build --release               # compile check, no board needed
cargo clippy --release
cargo run --release                 # flash (boards: QIO 80 MHz) and open the serial monitor
cargo run --release --features test-pattern   # boards only; also: boot-demo, scroll-bench
```

Each board's `.cargo/config.toml` sets the target, flash flags, its own `target/` dir and
`GAUGE_PANEL_SIZE` (with `force = true`). Building from `firmware/` or the wrong folder trips the
board's compile-time size assert in `main.rs`. On the 2.1" also run
`cargo clippy --release --features uart-log`: that feature changes which pins the CAN task
gets. A `uart-log` build (and `scroll-bench`, which turns it on) is bench-only: its log goes out
on the CAN transceiver's D whenever J10 is connected, until the CAN task's first received frame
takes GPIO43 off UART0 (`CanPins::log_tx`), so it must never be installed in the car.
The firmware crates have `test = false`: nothing runs tests on the device.

`tools/bench/` (Python, python-can) plays the car or the hub on a USB-CAN adapter. Its
`frames.py` repeats the link's byte tables on purpose, as an independent check, so a protocol
change touches `gauge-core/src/link.rs` and `frames.py` together.

**Formatting:** there is no `rustfmt.toml`, and the code is not rustfmt-formatted (lines run past
100 columns). Running `cargo fmt` rewrites hundreds of hunks, so don't run it. Match the
surrounding style by hand.

## Architecture

Three layers for the displays, plus the hub, with logic pushed as far down as it can go so it
is host-testable:

1. **`gauge-core`** (`no_std` + `alloc`): everything without hardware, including sensor math
   (`sensor.rs`), CAN frame decoding (`can.rs`), gauge specs and color zones (`gauges.rs`), the
   mixture's lean warning (`mixture.rs`), the SDF renderer, the menu, the brightness levels
   (`brightness.rs`), the `App` state machine, the pixel-shift schedule, touch gesture detection,
   and even chip-specific frame parsing (`cst9217.rs`). It also holds the display bus and every
   rule for transmitting: the frames and `DisplayLink`, which decides when a display may transmit
   (`link.rs`); the OBD-II mixture request and reply (`obd.rs`); and the hub's `Poller` and
   `DisplayPort`, which decide when the hub may transmit on each bus (`hub.rs`). Put new decode,
   parse or rule logic here, not in the firmware, so it gets unit tests.
2. **`firmware/common`** (`gauge-firmware`): the displays' chip drivers, the embassy tasks (CAN
   and touch), the settings store, and the shared frame loop `gauge_loop::run`. Boards plug into
   it through two traits, `Panel` (`panel.rs`) and `TouchController` (`touch.rs`), and give the
   CAN task its pins in `can::CanPins`.
3. **`firmware/boards/<board>`**: pins, power-up order, panel init tables, and small `#[task]`
   wrappers around the shared loops (embassy tasks can't be generic). Adding a board shouldn't
   change another board's folder; the README's "Adding a board" section has the steps.

**`firmware/hub`** is its own binary: `car.rs` (TWAI0 on the car's bus, the transceiver's Rs on
GPIO3, forwarding and polling), `display.rs` (TWAI1 on the display bus: listen-first, heartbeat,
engine frame, forwarded frames), `controller.rs` (starting a TWAI controller and releasing its
transmit pin, for both), `oil.rs` (the probe on ADC1) and `shared.rs` (the poller, stats and the
forward queue, behind a critical section). It logs over USB Serial/JTAG only.

### Data flow at runtime

- On a display, the CAN task (`firmware/common/src/can.rs`) fills every field of
  `sensors::READINGS`, a `critical_section::Mutex<Cell<Readings>>`: the car's frames, and the
  hub's oil temperature and AFR (`Readings::oil_temp_f`, `Readings::afr`) from its engine frame
  (0x602), taken only while the hub is present and cleared when it isn't. `Readings::headlights`
  (0x09A) is the one field no gauge shows: it dims the display. There is no sensor task: the oil
  temperature probe is on the hub. A `None` field means no valid reading (a fault, a timeout, no
  hub), and the gauge then shows `- -`.
- `gauge_loop::run` stores `App::wants_mixture()` (the mixture gauge on screen, menu open or not,
  demo off) in `can::MIXTURE_SHOWN` every pass; the CAN task reads it to decide whether to ask
  the hub for the mixture.
- The touch task turns controller samples into `Gesture`s on the `touch::GESTURES` channel.
- `gauge_loop::run` ticks at 30 fps. Each tick it drains gestures into
  `App::press/drag/long_press/tap/release`, calls
  `App::frame(now, &readings, &mut renderer, &mut canvas)`, which returns dirty `Rects`, and
  hands those to `Panel::present`. The setting changes (`saved::Setting`: the active or hot swap
  gauge, SHIFT SHOW, or either brightness level) returned by `App::tap` are persisted with
  `Settings::save`. Only a tap on a gauge page's `SELECT`, on SHIFT SHOW's value or on the
  BRIGHTNESS or AUTO DIM page's `SAVE` returns any, and only BRIGHTNESS's `SAVE` can return two;
  leaving a page with `BACK` or the menu timing out saves nothing. A double tap that swaps to the
  hot swap gauge is handled inside `App` and saves nothing. A full redraw is a dirty list of exactly `[SCREEN]`; `gauge_loop`
  resets its ticker after one, so test for exactly that rather than `bounds() == SCREEN`.
- `App::frame` also advances the menu's snap animation (`Menu::tick`), so a list slides into the
  selector over `menu::SLIDE_MS` whether or not gestures arrive. The same tick scrolls a value
  too long for its space, from its start each time an option settles or a page comes back.
- After presenting, `gauge_loop::run` sets the panel to `App::panel_pct()` whenever that changes.
  It is the only place that decides the panel's brightness: the level the BRIGHTNESS or AUTO DIM
  page is trying while one is open (`BACK` and the timeout drop it), otherwise the saved dimmed
  level while the headlights are on and the saved standard one while they aren't, mapped by the
  board's `brightness::Profile` so that 0% on the menu is still readable. Anything else that dims
  the display belongs there.
- `App::frame` feeds `readings.headlights` to `brightness::Headlights` every frame. A change counts
  after `HEADLIGHTS_SETTLE_MS`, the first reading at once, and a lost reading holds the last state.
- The dimmed level is never above the standard one. `App::keep` holds to that when a level is
  saved: lowering the standard level brings the dimmed one down with it (both are saved), and
  raising it leaves the dimmed one alone.
- `App::frame` feeds the RPM to the shift light (`shift::ShiftLight`) every frame, menu open or
  not: on the tach, the value it shows (demo sweep included); on other gauges, `readings.rpm`.
  `ShiftLight::dots` turns that into the six shift dots' colors, which `App` puts in the
  renderer's `View` where SHIFT SHOW applies (`None` elsewhere, all dim under the menu).
- Boost is computed, not received: `Readings::boost_psi()` = MAP − baro. Either one missing
  means no reading.
- On the mixture gauge `App::frame` also works out the lean-under-boost warning
  (`mixture::LeanWarning`, or `mixture::demo_warning` in demo mode) and passes it in the
  renderer's `View`.

### Panel size is a compile-time constant

`gauge-core/build.rs` reads `GAUGE_PANEL_SIZE` (default `480x480`) and generates `WIDTH`/`HEIGHT`.
It also rasterizes Science Gothic into 4-bit glyph atlases at that size. All layout lengths are
written at the 480 px design size and scaled with `px()` / `px_i()` (`gauge-core/src/lib.rs`).
Never hard-code pixel positions. A bad `GAUGE_PANEL_SIZE` value is a build error by design. For
rust-analyzer, open a board folder (or `firmware/hub`) rather than `firmware/`, so gauge-core
builds at that board's size and for that crate's target.

### Rendering invariants

- `Renderer` draws each gauge's static face once into a PSRAM buffer, then each frame
  recomposes only the regions whose segments, shift dots, readout or badge changed (face, lit
  track cut out, lit blocks, dots, readout, badge). A test requires that incremental updates
  produce exactly the same pixels as a full redraw. Keep that true, and call
  `Renderer::invalidate()` whenever something else draws over the screen (the menu does).
  Changed segments go in as arcs of up to `render::ARC`. Every region is added with
  `Rects::push`, which keeps overlapping rects apart: neighboring segments' boxes overlap, so
  merging them (as `Rects::add` does) would redraw the whole dial whenever many change at once.
- With the face, `prepare` also draws the `warning_face` (a second PSRAM buffer): the whole
  track cut and every block red. Under the warning, `compose` copies from it and rebuilds from
  the plain face only the boxes of segments showing another color. Both incremental and full
  redraws use that copy, so the incremental test can't catch a wrong warning face;
  `the_warning_ring_matches_lighting_every_segment_over_the_face` checks it against lighting
  every segment the long way.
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
  selector). A page change redraws everywhere either page draws (`drawn`). If the gauge on
  screen changes while the menu stays open, or a SHIFT SHOW step puts the dots on it or takes
  them off, the snapshot is retaken (a full redraw).
- The BRIGHTNESS and AUTO DIM pages (`menu::slider::Slider`, told apart by `brightness::Level`)
  are the menu pages that aren't a `menu::Page`: the selector is a slider, with −, `SAVE` and + in
  the row under it. AUTO DIM's stops at the standard level, where its track ends. They share the
  other pages' snapshot, header and selector shape. `App` keeps what is on screen as `Shown`, a
  list or the slider; a step on the page redraws only what `Slider::changes` gives. Unlike a list,
  it acts on the press (the slider, − and +) as well as on the tap (`SAVE` and `BACK`), and
  `Slider::tick` repeats − and + while held.

### Things that are deliberate on the hardware

- Large buffers (framebuffers, face, warning face, backdrop) live in PSRAM via `psram::alloc_pixels`. Ordinary
  heap allocations go to internal RAM first, because atomics don't work in PSRAM.
- Flash and PSRAM share a bus. Slow flash reads or any flash write can starve display DMA, which
  is why the boards flash at QIO 80 MHz and settings are an append-only 4-byte record log
  (`settings.rs`, with the record format in gauge-core's `saved.rs`) using esp-storage's NOR
  calls rather than plain `write`.
- `esp-println` is built without its `critical-section` feature (see `firmware/Cargo.toml`), so
  logging doesn't hold interrupts off and delay the RGB panel's vsync handling. Don't re-enable it.
- **Transmitting.** Every rule errs toward silence, lives in gauge-core with tests, and the
  firmware only follows it; any doubt about a transmit path is a stop-and-ask.
  - A display transmits only its mixture request (0x620), and only with the hub present (3
    heartbeats in a row), no foreign frame seen (the car lock: any ID the display bus never
    carries, or an extended or remote frame), the mixture gauge up (not demo), past the
    power-up hold (`link::POWER_UP_HOLD_MS`, which follows the TPS3840's CT capacitor) and no
    failure since the gauge came up, or since the hub last came back after going missing (a
    failure after the hub's last heartbeat is cleared when the hub goes missing; one with
    heartbeats after it, such as a miswired D, stays latched). Otherwise it is listen-only, its
    transmit pin released to a plain input (esp-hal's TWAI driver never lets go of it, even
    when dropped).
  - The hub's car side transmits only mixture requests to 0x7E0, under the four polling rules
    (`hub::Poller`): a display's request within 300 ms, the RPM frame live, no other tester for
    10 s, no transmit failure since requests last started. Otherwise its controller is
    listen-only with no transmit pin and Rs (GPIO3) is high; the panic hook
    (`car::custom_pre_backtrace`) releases Rs first thing, and a hang starves the 1 s TIMG1
    watchdog that only the car task feeds, whose core reset releases Rs and resets TWAI0.
  - Nothing else transmits on the car's bus.
  - The hub's display side transmits only after its listen-first check (`hub::DisplayPort`),
    in self-test mode, never as a self-reception request.
  - The hub never logs over UART0 (GPIO16 is the display bus's transmit line), and the 2.1"'s
    GPIO43 never carries the log in a car build.
- The 1.75" builds with 64-byte data cache lines (its `.cargo/config.toml`), for PSRAM speed. It
  never DMAs from PSRAM; the 2.1" does (its framebuffers), so it keeps esp-hal's 32 bytes.

### Adding a gauge

Several places enumerate gauges together: `GaugeKind` (including `ALL` and the stable
`to_u8`/`from_u8` codes persisted in flash; never renumber those) and its `GaugeSpec` in
`gauges.rs`, the gauge pages' rows (`ACTIVE_GAUGES`, `HOT_SWAP_GAUGES`) and `gauge_name` in
`menu.rs`, a `Readings` field and `Readings::get` in `app.rs`, the task that fills that field, and
the scenarios in `sim/src/main.rs`. Where the reading comes from adds more:

- **A CAN gauge:** its frame ID goes in the hub's car-ID list (`link::FORWARDED_IDS`, which also
  sets what a display accepts without latching its car lock) and in both hardware filters
  (`can::FILTER_GROUPS` for the displays, `hub::CAR_FILTER_GROUPS` for the hub's car side), and
  the hub must be reflashed along with the displays.
- **A sensor on the hub:** its value goes in the hub's engine frame (`link::EngineFrame`, 0x602;
  bytes 4–5 are reserved for oil pressure) or a reserved ID (0x604, 0x606), with a decoder in
  `link.rs`, a hub `Signal` in `firmware/common/src/can.rs` (fed only while the hub is present,
  like `Readings::oil_temp_f` and `Readings::afr`), the hub task that reads it, and the layout
  repeated in `tools/bench/frames.py`.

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