# Rusty Gauge

Oil temperature, boost, tachometer and coolant temperature gauges in Rust, for two round
Waveshare boards with a built-in ESP32-S3:

- [**ESP32-S3-Touch-LCD-2.1**](https://www.waveshare.com/wiki/ESP32-S3-Touch-LCD-2.1): 480×480
  round IPS panel (ST7701S over 16-bit RGB), CST820 touch.
- [**ESP32-S3-Touch-AMOLED-1.75**](https://www.waveshare.com/esp32-s3-touch-amoled-1.75.htm):
  466×466 round AMOLED panel (CO5300 over QSPI), CST9217 touch. Its cover glass is Ø49 mm,
  so it fits a standard **52 mm gauge pod**, which the 2.1" (Ø75 mm) doesn't.

Both run the same gauges from the same code; each board has a small crate of its own with its
pins, power-up order and panel size.

![Simulator screens](docs/screens.png)

## What it does

- One gauge at a time, full screen: **oil temp** (120–320 °F), **boost** (−15 to +10 psi),
  **coolant** temperature (120–270 °F) or **tach** (0–8000 RPM). Oil temp comes from an analog
  sensor through an ADC; boost, coolant, RPM and the gear are read from the car's CAN bus.
- The center shows the reading as a number, except on the tach: there the arc carries the
  RPM, and the center shows the current gear in large type: `1`–`6`, `N` or `R`.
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
- **Demo mode** sweeps the active gauge from minimum to maximum and back every 30 s (on the
  tach, the gear steps from 1 to 6 and back with it). While it is on, a small gold `D` shows
  in line with the units, at the lower-left end of the ring. Demo always starts off at
  power-up.
- The last selected gauge is remembered across power cycles.
- With no reading (ADC missing, open or shorted sensor, or no valid frame on the CAN bus for
  500 ms for RPM or MAP, or 2 s for coolant or barometric pressure) the readout shows `- -` and
  the segments go dark. On the 1.75" a shorted oil sensor reads as very hot instead (see its
  section). The tach's gear has its own check: with no gear frame for 500 ms, or a gear the
  car doesn't name, its center shows a single `−`, whether or not the RPM bar is lit.
- On the AMOLED board the picture moves by up to 2 px every 90 s against burn-in.

## Repository layout

| Path | What |
|---|---|
| `gauge-core/` | `no_std` library with all the logic: sensor math, CAN decoding, gauge definitions, renderer, menu, app state machine, pixel-shift schedule, touch-frame decoding. Unit-tested on the host. |
| `gauge-core/build.rs` | Rasterizes Science Gothic (variable font, chosen weight and width) into 4-bit glyph atlases at build time, for the panel size being built. |
| `sim/` | Desktop simulator. Renders screens with the same code to `sim/out/<width>x<height>/`. |
| `firmware/` | ESP32-S3 firmware (esp-hal 1.2, esp-rtos and embassy). Its own Cargo workspace, built with the `esp` toolchain. |
| `firmware/common/` | Shared firmware library: the frame loop, the sensor, CAN and touch loops, settings, and chip drivers (ST7701 and its RGB stream, CO5300, CST820, CST9217, TCA9554, ADS1115, the ESP32's ADC2). |
| `firmware/boards/lcd-2-1/` | The 2.1" board: its pins, power-up order, panel size and build settings. |
| `firmware/boards/amoled-1-75/` | The 1.75" AMOLED board, likewise. |
| `assets/fonts/` | Science Gothic and its license (SIL OFL 1.1). |

## Boards

### Waveshare ESP32-S3-Touch-LCD-2.1

**Sensors (ADS1115).** The board has no free analog pins, so it reads the oil temperature
sensor through an **ADS1115** 16-bit ADC on its 4-pin I2C connector.

| ADS1115 | Connect to |
|---|---|
| VDD | 3V3 (I2C connector) |
| GND | GND |
| SDA / SCL | SDA (GPIO15) / SCL (GPIO7) on the I2C connector |
| ADDR | GND (address 0x48) |
| AIN0 | Oil temp thermistor divider output: thermistor from 3V3 to AIN0, 4.7 kΩ fixed resistor from AIN0 to GND |
| AIN3 | 3V3, optional; makes the thermistor reading ratiometric. Without it, 3.30 V is assumed. |

The other devices on that bus use addresses 0x15 (touch), 0x20 (I/O expander), 0x51 (RTC)
and 0x6B (IMU).

**CAN:** the transceiver's RXD goes to GPIO44, marked RXD on the 12-pin header.

**Design notes:**

- **Display**: two 460 KB RGB565 framebuffers in PSRAM. LCD_CAM streams one to the panel in
  DPI mode, through a circular DMA descriptor chain (after esp-hal's `touch_paint` example),
  while the CPU draws the next frame into the other.
  - Buffers swap in the vertical blanking interval, so the panel never shows a half-drawn
    frame (no tearing through the readout). The changed area is then copied across so both
    buffers stay identical and drawing stays incremental.
  - Panel init sequence and timings come from Waveshare's ESP-IDF demo. The pixel clock is
    16 MHz (about 58 fps) to leave PSRAM bandwidth for the CPU.
  - The RGB stream needs framebuffer rows that are a multiple of 64 bytes (a width divisible
    by 32). A compile-time check catches widths that aren't.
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

### Waveshare ESP32-S3-Touch-AMOLED-1.75

**Wiring.** The oil temperature sensor goes straight to the ESP32's own ADC (ADC2) on the 8-pin
header:

| Header pin | Connect to |
|---|---|
| 3V3 / GND | Sensor supply and ground |
| GPIO16 | Oil temp thermistor divider output: thermistor from 3V3 to GPIO16, 4.7 kΩ fixed resistor from GPIO16 to GND |
| GPIO44 (RXD) | CAN transceiver RXD |

The 3V3 rail isn't measured; 3.30 V is assumed. The board starts by itself when 5 V appears,
with the AXP2101 power chip at its defaults.

The oil temperature probe and the CAN transceiver share the header's 3V3 and GND (more in
[Wiring the oil temperature probe](#wiring-the-oil-temperature-probe) and
[Tachometer, gear, coolant temperature and boost](#tachometer-gear-coolant-temperature-and-boost-can-bus)):

![Oil temperature probe and 4.7 kΩ divider wired to 3V3, GPIO16 and GND on the 1.75" board's 8-pin header](docs/amoled-1-75-oil-temp-wiring.svg)

![SN65HVD230 CAN transceiver wired between the OBD-II port and the 1.75" board's 8-pin header](docs/amoled-1-75-can-wiring.svg)

**ADC limits.** ADC2 can't be used while Wi-Fi runs, and this firmware has no Wi-Fi. Each
reading averages 16 conversions with eFuse calibration. Oil temp uses 11 dB attenuation, good
to about 3.1 V. A shorted oil sensor would put 3.3 V on GPIO16, where the ADC saturates near
3.1 V, so it reads as very hot oil rather than `- -`. An unplugged sensor reads 0 V and shows
`- -`.

**Design notes:**

- **Display**: the CO5300 keeps its own copy of the frame, so nothing streams continuously.
  The CPU draws into one framebuffer in PSRAM, and only the windows that changed go out over
  QSPI (80 MHz, four data lines), packed into an internal-RAM buffer for the DMA.
  - Each update starts on the panel's tearing-effect (TE) signal, at the start of its
    blanking, so small updates finish before the scan reaches them and the readout never
    tears. If TE doesn't come within 25 ms the update goes out anyway; the log counts these as
    TE misses.
  - Panel init sequence from Waveshare's BSP. The visible area starts 6 columns into the
    controller's memory.
- **Burn-in protection**: AMOLED pixels wear with use, and a gauge face keeps the same ticks
  and numbers lit for hours.
  - **Pixel shift**: every 90 s the whole picture moves by 1 px, staying within ±2 px of center
    and visiting all 25 offsets every 37.5 min. Each boot starts at a random point on that
    path, so short drives don't all wear the same few offsets. The schedule is in
    `gauge-core/src/pixel_shift.rs`.
  - **Brightness**: 60% (`BRIGHTNESS_PCT` in `firmware/boards/amoled-1-75/src/main.rs`).
    Wear rises with brightness, so use the lowest that reads well in daylight.
- **Touch**: the CST9217's axes run opposite to the panel's, so the board mirrors both. If the
  controller stops answering (for example after a brown-out while the engine cranks), it is
  reset after five failed reads.

## Sensors

### Oil temperature

The conversion takes volts at the ADC input, so any ADC can feed it:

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

Sensors sit behind the `SensorSource` trait in `firmware/common/src/sensors.rs`, with two
backends: the ADS1115 and the ESP32's own ADC2 (`firmware/common/src/esp_adc.rs`).

### Wiring the oil temperature probe

The probe is a two-wire oil temperature sender with a **50 kΩ NTC thermistor** inside
([the one used here](https://www.amazon.com/dp/B0D5GSK919)). The calibration curve agrees: it
gives about 52 kΩ at 25 °C (B25/85 ≈ 3990 K), falling to about 1.2 kΩ at 285 °F. It sits on
the high side of a divider, with the 4.7 kΩ fixed resistor at the board end:

```
3V3 ──── probe ────┬──── ADC input
                   │
                 4.7 kΩ
                   │
GND ───────────────┘
```

| | 2.1" | 1.75" |
|---|---|---|
| ADC input | ADS1115 **A0** | **GPIO16** on the 8-pin header |
| Probe's 3V3 | the I2C connector's 3V3 (the same 3V3 as the ADS1115's VDD) | **3V3** on the 8-pin header |
| 4.7 kΩ from the input to | GND | **GND** on the 8-pin header |
| 3V3 rail measured | optional: ADS1115 **A3** to 3V3 | no; 3.30 V is assumed |

The 1.75" board's section has [a full diagram](#waveshare-esp32-s3-touch-amoled-175) of this
wiring.

- **Orientation:** the probe is a thermistor, so either of its wires can go to 3V3.
- **Isolation:** neither wire may touch ground or the engine block, because one of them
  carries 3V3. This only works with a two-wire probe whose wires are isolated from its
  housing; a one-wire sender grounded through its threads doesn't fit this circuit.
- **Fixed resistor:** use 4.7 kΩ, not the old gauge's 10 kΩ. The firmware assumes it
  (`R_FIXED` in `gauge-core/src/sensor.rs`).
- **Expected voltages** at the input: about 0.66 V at 120 °F, 2.65 V at 285 °F and 2.88 V at
  320 °F, the top of the gauge.
- **Bench test:** put a second 4.7 kΩ resistor where the probe goes. The oil gauge should read
  about 194 °F (185–205 °F is fine). With the input left open it shows `- -`.

### Tachometer, gear, coolant temperature and boost (CAN bus)

The tach (with the gear in its center), coolant and boost gauges read the MX-5 ND's
high-speed CAN bus (500 kbit/s), using the ESP32-S3's built-in CAN controller (TWAI) and an
external 3.3 V CAN transceiver. The controller's hardware filter passes the four frames
0x202, 0x420, 0x0FD and 0x166. Its two halves each match a pair of them under a mask, so they
also pass other IDs that differ from a pair only where the pair differs (80 of the 2048 IDs in
all, some of them busy). One of those is 0x165, which the gear uses; the decoders drop the
rest:

| Signal | Frame | Bytes | Encoding |
|---|---|---|---|
| Engine RPM | **0x202** | 0–1, big-endian | quarter-RPM units |
| Coolant temperature | **0x420** | 0 | °C + 40, unsigned (the standard OBD-II encoding) |
| Manifold absolute pressure | **0x0FD** | 6 | kPa − 2, unsigned; 0xFF is invalid |
| Barometric pressure | **0x166** | low nibble of 4, then 5 (12 bits) | (kPa + 267) × 10, unsigned; outside 50–110 kPa counts as invalid |
| Gear | **0x0FD** | bits 3–1 of 2 | 1–6 is that gear; 0 and 7 are unknown (the last gear stays) |
| Neutral | **0x165** | bits 4–3 of 4 | 1 in gear, 2 in neutral |
| Reverse | **0x165** | bits 1–0 of 3 | both set in reverse (bit 0 alone is cruise control on) |

**The gear** shows reverse first, then neutral, then the gear number. An unknown number (0
or 7), which the engine computer may send mid-shift, keeps the last gear on screen rather
than flash `−`. With no gear known yet, or no gear frame for 500 ms, it shows `−`. The gear number is the engine computer's own, confirmed
on a 2022 Japanese ND2 by the ND DBC's author
([issue #15](https://github.com/berumiya/CAN_DBC_6thGenMazda/issues/15)) and on a 2015
Japanese ND1 (1.5 L, six-speed) in
[takakka/CAN_DBC_MAZDA_MX-5_2015](https://github.com/takakka/CAN_DBC_MAZDA_MX-5_2015), which
notes it may lag a shift. The neutral bits come from the ND DBC and that ND1 DBC, and the
reverse bits from the ND1 DBC, which saw both set in reverse. Both DBCs also call all of
byte 3 a cruise-control field with 1 = on, so bit 0 alone doesn't count as reverse. A
contributor to the ND DBC saw byte 4 = 0xC8 in reverse instead
([PR #32](https://github.com/berumiya/CAN_DBC_6thGenMazda/issues/32)): bits 7–6 of byte 4 =
3. That field is logged but not shown. None of these have been checked on a US 2.0 L yet,
so the CAN task logs a `CAN gear:` line whenever a raw gear field changes, with 0x165's
clutch byte (2) and its engine-to-road-speed ratio (bytes 6–7) alongside. It logs at most
one line every 100 ms, always ending on the latest state, so a field that changes in every
frame can't hold up the CAN task.

**Boost** is manifold pressure less barometric pressure: `psi = (MAP − baro) × 0.145038`.
It needs both; with either missing, the gauge shows `- -` rather than assume an atmosphere.
Both come from the engine computer: MAP from the car's MAP sensor (here a 3-bar unit, with a
tune to match), barometric pressure from a sensor inside the computer itself. The MAP byte
goes up to 256 kPa, about +22 psi at sea level.

Sources: the
[RaceCapture MX-5 mapping](https://docs.google.com/spreadsheets/d/1uqwIMof9DdaEv0EkWHXe70XNGt0FGeDxpbMAgfKbbdk)
and [mx5things.blog](https://mx5things.blog/2017/02/18/can-bus-sniffer/), cross-checked
against the ND1/ND2 DBC in
[berumiya/CAN_DBC_6thGenMazda](https://github.com/berumiya/CAN_DBC_6thGenMazda) and comma.ai's
[opendbc](https://github.com/commaai/opendbc) `mazda_2017.dbc` (CX-5, CX-9, Mazda 3 and 6,
which share the MX-5's electrical architecture). The ND DBC covers 2015–2023 cars, the US
2016–2018 ND1 included. The two pressures come from that DBC, whose author decoded them on
a bench engine computer against its own readings in FORScan (issues
[#8](https://github.com/berumiya/CAN_DBC_6thGenMazda/issues/8) for MAP and
[#22](https://github.com/berumiya/CAN_DBC_6thGenMazda/issues/22) for barometric pressure).
[gitgc/mx5-miata-nd2-obd-can](https://github.com/gitgc/mx5-miata-nd2-obd-can) confirms the MAP
byte on 2020–2021 ND2s; barometric pressure has no second source. The decoding is in
`gauge-core/src/can.rs` and the driver in `firmware/common/src/can.rs`.

**Checks on the car (boost):**

1. **Key on, engine off.** The manifold is at outside pressure, so boost reads 0.0 psi
   (±0.2), and in the serial log's 10 s line MAP and baro agree to within about 1 kPa. This
   checks the MAP offset and the barometric decoding together. If MAP reads about 2 kPa
   above baro (boost about +0.3 psi), the MAP offset is 0, not +2 (`MAP_OFFSET_KPA` in
   `gauge-core/src/can.rs`).
2. **The serial log at startup** shows `CAN: receiving MAP (0x0fd)` and `CAN: receiving
   barometric pressure (0x166)`. If the second never appears, this engine computer either
   doesn't send 0x166 or sends values outside 50–110 kPa (a different scaling), and the boost
   gauge shows `- -`.
3. **A pull above about 2 psi.** Boost keeps climbing past +2 psi. If it stops there, the
   engine computer caps the broadcast at the stock sensor's 115 kPa.

**Checks on the car (gear):**

1. **Key on, engine off.** In neutral the tach shows `N`. With the clutch in, move through
   the gears: if the digit follows the lever, so do the `0x0fd gear bits` in the `CAN gear:`
   lines. If they stay at 0 until the car moves, the engine computer works the gear out
   while driving, and check 3 is the real test.
2. **Reverse** shows `R`, with `reverse bits 3` in the `CAN gear:` lines. If it doesn't,
   those lines show which field moves when reverse goes in: `reverse bits` (1 alone
   wouldn't count), or `reverse select` (3 is PR #32's reverse; byte 4 = 0xC8 also reads as
   select 1).
3. **A drive through all six gears.** The digit follows each shift, perhaps a little late,
   with no `−` in between. If `0x0fd gear bits` stays at 0 or never reaches 6, the `ratio`
   in the same lines is the fallback:
   [gitgc's thresholds](https://github.com/gitgc/mx5-miata-nd2-obd-can) bucket it into gears
   (above 4000 is 1st or neutral, then 2500, 1800, 1400, 1100 and 800 for 2nd to 6th).
4. **Cruise control on** in 5th or 6th still shows the digit, not `R`, with `reverse bits
   1` in the log.

The controller runs **listen-only**: it never transmits or acknowledges, so it can't
disturb the car's bus. That's why only the transceiver's receive line is connected.

![SN65HVD230 wiring between the OBD-II port and the 2.1" board](docs/can-wiring.svg)

The diagram shows the 2.1"; the 1.75" is wired the same way to its 8-pin header (see
[its diagram](#waveshare-esp32-s3-touch-amoled-175)).

| Transceiver | Connect to |
|---|---|
| VCC | 3V3 |
| GND | GND (and OBD-II pins 4/5) |
| RXD (R) | GPIO44 (marked RXD on both boards' headers) |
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
cargo test -p gauge-core          # sensor math, CAN decoding, scales, zones, menu, renderer, ...
cargo run -p sim                  # writes sim/out/480x480/*.png and a contact sheet
cargo run -p sim -- sweep         # also writes one frame per second of a 30 s demo sweep
GAUGE_PANEL_SIZE=466x466 cargo test -p gauge-core   # tests at another panel size
GAUGE_PANEL_SIZE=466x466 cargo run -p sim          # screens at another panel size
```

### Firmware

Build from the board's folder: its `.cargo/config.toml` sets the target, the flash settings and
the panel size. Plug the board in by USB-C, then:

```sh
. ~/export-esp.sh                            # Linux and macOS, once per terminal
cd firmware/boards/amoled-1-75               # or firmware/boards/lcd-2-1
cargo run --release                          # build, flash and open the serial monitor
cargo run --release --features test-pattern  # color bars and alignment marks, for bring-up
cargo run --release --features boot-demo     # start with demo mode on
cargo run --release --features scroll-bench  # scroll the menu by itself, to time scroll frames
```

Both boards flash with **QIO at 80 MHz**; the `cargo run` runner does this. On the 2.1",
espflash's default, DIO at 40 MHz, makes the picture jump while the gauge animates (see its
design notes). If you call espflash yourself, pass `--flash-mode qio --flash-freq 80mhz`.

Every 10 s the serial log reports the readings, render timing, full redraws and the panel's
own numbers: late frames on the 2.1"; pushes, the slowest push and TE misses on the 1.75". In
demo mode it also logs each turn of the sweep, about 15 000 ms apart. Ctrl+C closes the
monitor.

**Editor:** open a board's folder (for example `firmware/boards/amoled-1-75`) rather than
`firmware/`, so rust-analyzer reads that board's `.cargo/config.toml` and builds gauge-core
at its panel size. Opened at `firmware/`, gauge-core builds at 480×480 and the 1.75"'s size
check shows as an error.

## Design notes

- **Resolution**: the layout was designed at 480×480, and every length is scaled from that
  design, font sizes included. Each board sets its panel size as `GAUGE_PANEL_SIZE` in its
  `.cargo/config.toml`; gauge-core reads it at build time, and each board's `main.rs` checks
  it, so building a board from the wrong folder is a compile error. Check a new size with
  `GAUGE_PANEL_SIZE=<w>x<h> cargo run -p sim`. The scale follows the shorter side, so on a
  rectangular panel the dial fills the height.
- **Rendering**: each gauge's static face (track, ticks, numbers, labels) is drawn once into
  a PSRAM buffer.
  - Each frame recomposes only the regions whose segments, readout or demo `D` changed. A demo
    sweep touches about 2% of the screen per frame.
  - Shapes are anti-aliased with signed distance functions.
  - A test checks that incremental updates produce exactly the same pixels as a full redraw.
- **Menu**: opening the menu snapshots the dimmed gauge into another PSRAM buffer. Scroll
  frames copy from that snapshot and redraw only where options were and now are, reusing each
  label's cached mask. A scroll frame renders in about 11 ms on the 2.1".

## Adding a board

1. Copy a board folder under `firmware/boards/` whose panel and chips are closest, and rename
   its package.
2. In its `.cargo/config.toml`, set `GAUGE_PANEL_SIZE` (and the flash settings if they
   differ). Update the size check in its `main.rs`.
3. In `main.rs`, set the pins and the power-up order: PSRAM, settings, buses, panel, first
   frame, brightness, then the touch, sensor and CAN tasks and the shared frame loop
   (`gauge_firmware::gauge_loop::run`).
4. Reuse the drivers in `firmware/common/`, or add one there for a new chip: a display
   implements `Panel`, a touch controller `TouchController`, an ADC `SensorSource`.
5. Embassy tasks can't be generic, so the board declares small `#[task]` wrappers that call
   the shared loops (`touch::run`, `sensors::run`) with its own types. See the existing
   boards.
6. Run the simulator at the new size, then the board's `test-pattern` feature to check
   colors, byte order and alignment.

Nothing in another board's folder needs to change.

## License

The code is licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE.md). You may use,
modify and share it for any noncommercial purpose, such as personal or hobby use, as long as
anyone you pass it to also gets the license and its `Required Notice:` line. Commercial use,
including of modified versions, is not permitted.

Science Gothic is © Font Detective LLC under the SIL Open Font License 1.1
(`assets/fonts/OFL.txt`). The Rust libraries the firmware depends on keep their own licenses.
