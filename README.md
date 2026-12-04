# Rusty Gauge

Oil temperature, boost, tachometer and coolant temperature gauges in Rust for the
[Waveshare ESP32-S3-Touch-LCD-2.1](https://www.waveshare.com/wiki/ESP32-S3-Touch-LCD-2.1)
(480×480 round IPS panel, ST7701S over 16-bit RGB, CST820 touch).

![Simulator screens](docs/screens.png)

## What it does

- One gauge at a time, full screen: **oil temp** (120–320 °F), **boost** (−15 to +10 psi),
  **coolant** temperature (120–270 °F) or **tach** (0–8000 RPM). Oil temp and boost come from
  analog sensors through an ADC; coolant and RPM are read from the car's CAN bus.
- A 270° arc of 30 segments lights up over a grey track:
  - **Oil temp**: azure below 160 °F, green from 160, gold from 260, red from 285.
  - **Boost** grows out from 0 psi in both directions: red for vacuum, azure for boost.
    Vacuum gets a compressed first third of the arc (90°).
  - **Coolant**: azure below 160 °F, green from 160, gold from 220, red from 240. A warmed-up
    engine sits near the top of the arc.
  - **Tach**: azure, turning gold from 6200 RPM and red from 6800.

  The thresholds are constants in `gauge-core/src/gauges.rs` (`OIL_*_F`, `COOLANT_*_F`,
  `TACH_SHIFT_RPM` and `TACH_REDLINE_RPM`).
- **Tap anywhere** to open the menu: `BOOST`, `OIL TEMP`, `COOLANT`, `TACH` and
  `DEMO: ON/OFF`. Tapping an option selects that gauge (or toggles demo mode) and closes the
  menu. Tapping anywhere else, or 8 s without touching it, just closes it. Four options fit
  at a time, so drag the list up or down to reach the rest. The menu opens with the active
  gauge in view, and options fade out at the top or bottom while more are hidden beyond.
- **Demo mode** sweeps the active gauge from minimum to maximum and back every 30 s. A gold
  `DEMO` badge shows while it is on. Demo always starts off at power-up.
- The last selected gauge is remembered across power cycles.
- With no reading (ADC missing, open or shorted sensor, or no valid frame on the CAN bus for
  500 ms for RPM or 2 s for coolant) the readout shows `- -` and the segments go dark.

## Repository layout

| Path | What |
|---|---|
| `gauge-core/` | `no_std` library with all the logic: sensor math, CAN decoding, gauge definitions, renderer, menu, app state machine. Unit-tested on the host. |
| `gauge-core/build.rs` | Rasterizes Science Gothic (variable font, chosen weight and width) into 4-bit glyph atlases at build time. |
| `sim/` | Desktop simulator. Renders screens with the same code to `sim/out/<width>x<height>/`. |
| `firmware/` | ESP32-S3 firmware (esp-hal 1.2, esp-rtos and embassy). Its own Cargo workspace, built with the `esp` toolchain. |
| `firmware/common/` | Shared firmware library: the frame loop, sensor, CAN and touch tasks, settings, and chip drivers. |
| `firmware/boards/lcd-2-1/` | The 2.1" board: its pins, power-up order, panel size and build settings. |
| `assets/fonts/` | Science Gothic and its license (SIL OFL 1.1). |

## Sensors

### Oil temperature and boost

Both conversions take volts at the ADC input, so any ADC can feed them:

- **Boost**: `psi = V × 19.8591 − 13.88`, with V at AIN1. The MAP sensor feeds AIN1 through a
  2/3 divider (see Wiring), so at the sensor's own output this is `psi = V × 13.2394 − 13.88`.
  Below 0.02 V at AIN1 (about −13.5 psi, more vacuum than an engine pulls) the sensor counts
  as disconnected.
- **Oil temp**: a Steinhart–Hart curve. The thermistor sits on the high side of a divider
  with a **4.7 kΩ** fixed resistor to ground (`R_FIXED` in `gauge-core/src/sensor.rs`; set it
  to the resistor you use). With `x = V_out / V_3v3`, the thermistor's resistance in units of
  10 kΩ is `r = (R_FIXED / 10 kΩ) · (1 − x)/x`, and `1/T = A + B·ln r + C·(ln r)³`, where
  A = 2.945005e-3, B = 2.558579e-4 and C = −2.471206e-6. The curve was fitted to an 83-point
  calibration table for the sensor and matches every point to within 0.92 °C (`cargo test`
  checks this). A divider ratio below 0.005 or above 0.99 means an open or shorted sensor:
  with 4.7 kΩ, colder than about 5 °F or hotter than about 461 °F.
  - 4.7 kΩ rather than the old gauge's 10 kΩ keeps hot oil well under the ESP32 ADC's
    ~3.1 V ceiling: about 2.65 V at 285 °F (7.6 mV per °F there), 0.66 V at 120 °F and
    0.07 V at 32 °F.

### Wiring (ADS1115)

The board has no free ADC1 pins, so the first sensor backend is an **ADS1115** 16-bit ADC on
the board's 4-pin I2C connector. Sensors sit behind the `SensorSource` trait in
`firmware/common/src/sensors.rs`, so another ADC can be swapped in.

| ADS1115 | Connect to |
|---|---|
| VDD | 3V3 (I2C connector) |
| GND | GND |
| SDA / SCL | SDA (GPIO15) / SCL (GPIO7) on the I2C connector |
| ADDR | GND (address 0x48) |
| AIN0 | Oil temp thermistor divider output: thermistor from 3V3 to AIN0, 4.7 kΩ fixed resistor from AIN0 to GND |
| AIN1 | MAP sensor output through three 1 kΩ resistors in series to GND, tapped after the first: AIN1 sees 2/3 of the sensor's output (5 V becomes 3.33 V) |
| AIN3 | 3V3, optional; makes the thermistor reading ratiometric. Without it, 3.30 V is assumed. |

The other devices on that bus use addresses 0x15 (touch), 0x20 (I/O expander), 0x51 (RTC)
and 0x6B (IMU).

### Tachometer and coolant temperature (CAN bus)

The tach and coolant gauges read the MX-5 ND's high-speed CAN bus (500 kbit/s), using the
ESP32-S3's built-in CAN controller (TWAI) and an external 3.3 V CAN transceiver. The
controller's hardware filter passes only these two frames:

| Signal | Frame | Bytes | Encoding |
|---|---|---|---|
| Engine RPM | **0x202** | 0–1, big-endian | quarter-RPM units |
| Coolant temperature | **0x420** | 0 | °C + 40, unsigned (the standard OBD-II encoding) |

Sources: the
[RaceCapture MX-5 mapping](https://docs.google.com/spreadsheets/d/1uqwIMof9DdaEv0EkWHXe70XNGt0FGeDxpbMAgfKbbdk)
and [mx5things.blog](https://mx5things.blog/2017/02/18/can-bus-sniffer/), cross-checked
against the ND1/ND2 DBC in
[berumiya/CAN_DBC_6thGenMazda](https://github.com/berumiya/CAN_DBC_6thGenMazda) and comma.ai's
[opendbc](https://github.com/commaai/opendbc) `mazda_2017.dbc` (CX-5, CX-9, Mazda 3 and 6,
which share the MX-5's electrical architecture). The ND DBC covers 2015–2023 cars, the US
2016–2018 ND1 included. The decoding is in `gauge-core/src/can.rs` and the driver in
`firmware/common/src/can.rs`.

The controller runs **listen-only**: it never transmits or acknowledges, so it can't
disturb the car's bus. That's why only the transceiver's receive line is connected.

![SN65HVD230 wiring between the OBD-II port and the ESP32-S3 board](docs/can-wiring.svg)

| Transceiver | Connect to |
|---|---|
| VCC | 3V3 |
| GND | GND (and OBD-II pins 4/5) |
| RXD (R) | GPIO44 (marked RXD on the 12-pin header) |
| TXD (D) | 3V3, so the transceiver stays recessive |
| CANH / CANL | OBD-II pin 6 / pin 14 |
| Rs / S / STBY | GND (normal mode, high speed) |

Use a transceiver that runs on 3.3 V, such as an SN65HVD230 module. Don't add a 120 Ω
termination: the car's bus is already terminated, so remove or cut it if your module has one.
Power the gauge from switched 12 V (through a buck converter), not the OBD port's always-on
pin 16, or it will drain the battery.

## Building

### One-time setup

```sh
cargo install espup espflash --locked
espup install --targets esp32s3   # Xtensa Rust toolchain ("esp" channel)
```

- Run these outside `firmware/`. Its `rust-toolchain.toml` selects the `esp` toolchain, which
  doesn't exist until `espup install` has run.
- On Linux, espflash needs the libudev headers and pkg-config to build
  (`sudo apt install libudev-dev pkg-config` on Debian and Ubuntu).
- On Linux and macOS, run `. ~/export-esp.sh` in each new terminal before building the
  firmware, so the Xtensa linker is on `PATH`, or add that line to your shell's startup file.
  On Windows, open a new terminal after installing, or run `~/export-esp.ps1`.

### Host: tests and simulator

```sh
cargo test -p gauge-core          # sensor math, CAN decoding, scales, zones, menu, renderer
cargo run -p sim                  # writes sim/out/480x480/*.png and a contact sheet
cargo run -p sim -- sweep         # also writes one frame per second of a 30 s demo sweep
GAUGE_PANEL_SIZE=466x466 cargo test -p gauge-core   # tests at another panel size
GAUGE_PANEL_SIZE=466x466 cargo run -p sim          # screens at another panel size
```

### Firmware

Build from the board's folder: its `.cargo/config.toml` sets the target, the flash settings and
the panel size. Plug the board in by either USB-C port, then:

```sh
. ~/export-esp.sh                            # Linux and macOS, once per terminal
cd firmware/boards/lcd-2-1
cargo run --release                          # build, flash and open the serial monitor
cargo run --release --features test-pattern  # color bars and alignment marks, for bring-up
cargo run --release --features boot-demo     # start with demo mode on
cargo run --release --features scroll-bench  # scroll the menu by itself, to time scroll frames
```

Flash with **QIO at 80 MHz**; the `cargo run` runner does this. espflash's default, DIO at
40 MHz, makes the picture jump while the gauge animates (see Design notes). If you call espflash
yourself, pass `--flash-mode qio --flash-freq 80mhz`.

Every 10 s the serial log reports the readings, render timing, full redraws and late panel
frames. In demo mode it also logs each turn of the sweep, about 15 000 ms apart. Ctrl+C closes
the monitor.

## Design notes

- **Display**: two 460 KB RGB565 framebuffers in PSRAM. LCD_CAM streams one to the panel in
  DPI mode, through a circular DMA descriptor chain (after esp-hal's `touch_paint` example),
  while the CPU draws the next frame into the other.
  - Buffers swap in the vertical blanking interval, so the panel never shows a half-drawn
    frame (no tearing through the readout). The changed area is then copied across so both
    buffers stay identical and drawing stays incremental.
  - Panel init sequence and timings come from Waveshare's ESP-IDF demo. The pixel clock is
    16 MHz (about 58 fps) to leave PSRAM bandwidth for the CPU.
- **Resolution**: the layout was designed at 480×480, and every length is scaled from that
  design, font sizes included. For a panel with a different resolution, set `GAUGE_PANEL_SIZE`
  in the board's `.cargo/config.toml` and check the result with
  `GAUGE_PANEL_SIZE=<w>x<h> cargo run -p sim`. The scale follows the shorter side, so on a
  rectangular panel the dial fills the height.
  - The 2.1" board's panel setup (the ST7701S init sequence, timings and pins) is in
    `firmware/boards/lcd-2-1/`.
  - The 2.1"'s RGB stream needs framebuffer rows that are a multiple of 64 bytes (a width
    divisible by 32). A compile-time check catches widths that aren't.
- **Rendering**: each gauge's static face (track, ticks, numbers, labels) is drawn once into
  a third PSRAM buffer.
  - Each frame recomposes only the regions whose segments, readout or badge changed. A demo
    sweep touches about 2% of the screen per frame.
  - Shapes are anti-aliased with signed distance functions.
  - A test checks that incremental updates produce exactly the same pixels as a full redraw.
- **Menu**: opening the menu snapshots the dimmed gauge into a fourth PSRAM buffer. Scroll
  frames copy from that snapshot and redraw only where options were and now are, reusing each
  label's cached mask. A scroll frame renders in about 11 ms on the board.
- **Keeping the panel fed**: the LCD clocks pixels out on schedule whether or not the DMA has
  delivered them, so any stall on the PSRAM bus slides the rest of that frame sideways.
  - The DMA is restarted from the top of the framebuffer in every vertical blanking interval
    (as ESP-IDF does), so a stall can spoil at most one frame.
  - Flash and PSRAM share a bus, so slow flash reads cause stalls. With flash at QIO 80 MHz,
    no late frames were measured during a demo sweep. With DIO 40 MHz, about one frame in 15
    was late.
  - Anything that keeps interrupts off for long delays the restart into the visible frame.
    So esp-println is built without its interrupt-disabling lock.
  - Flash *writes* stall PSRAM for longer. The settings store is an append-only log, so a save
    programs one 4-byte record and erases a sector only once per ~1000 saves.

## License

The code is licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE.md). You may use,
modify and share it for any noncommercial purpose, such as personal or hobby use, as long as
anyone you pass it to also gets the license and its `Required Notice:` line. Commercial use,
including of modified versions, is not permitted.

Science Gothic is © Font Detective LLC under the SIL Open Font License 1.1
(`assets/fonts/OFL.txt`). The Rust libraries the firmware depends on keep their own licenses.
