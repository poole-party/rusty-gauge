# Rusty Gauge

Oil temperature, boost, tachometer, coolant temperature and intake air temperature gauges in
Rust, for two round Waveshare boards with a built-in ESP32-S3:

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
  **coolant** temperature (120–270 °F), **tach** (0–8000 RPM) or **intake air** temperature
  (30–180 °F). Oil temp comes from an analog sensor through an ADC; boost, coolant, RPM and
  intake air temperature are read from the car's CAN bus.
- A 270° arc of 30 segments lights up over a grey track:
  - **Oil temp**: azure below 160 °F, green from 160, gold from 260, red from 285.
  - **Boost** grows out from 0 psi in both directions: red for vacuum, azure for boost.
    Vacuum gets a compressed first third of the arc (90°).
  - **Coolant**: azure below 160 °F, green from 160, gold from 220, red from 240. A warmed-up
    engine sits near the top of the arc.
  - **Tach**: azure, turning gold from 6200 RPM and red from 6800. The shift dots (below)
    flash the same colors.
  - **Intake air**: azure below 60 °F, green from 60, gold from 135, red from 150. Hot charge
    air makes the engine prone to knock under boost; no ND figure for a safe limit was found,
    so these are judgment calls to check against the tune.

  The thresholds are constants in `gauge-core/src/gauges.rs` (`OIL_*_F`, `COOLANT_*_F`,
  `TACH_SHIFT_RPM`, `TACH_REDLINE_RPM` and `INTAKE_*_F`).
- **Shift light**: six dots in the gap at the bottom of the dial, three each side of the
  gauge's name, dim until the RPM nears the shift point. They count down to it, lighting green
  in pairs from the outside in at 5000, 5400 and 5800 RPM. From 6200 RPM all six flash gold,
  and from 6800 red, four times a second (dim on the off beat). Each threshold has 100 RPM of
  hysteresis: a pair goes out 100 RPM below where it lit, the flash stops below 6100, and red
  turns back to gold below 6700, so an engine held at one doesn't make them flicker.
  `SHIFT SHOW` in the menu picks where they show: on every gauge, from the RPM on the CAN bus;
  only on the tach (the default), where they follow what the tach shows, demo sweep included;
  or nowhere. With no RPM reading they stay dim, as they do under the open menu. The
  countdown's thresholds are `COUNTDOWN_RPM` in `gauge-core/src/shift.rs`.
- **Hold a finger on the gauge for 1 s** to open the menu. A red selector sits fixed across
  the middle of the screen, running in from its left edge just past the page's longest
  option, so the main page's short options leave room for long gauge names. Drag the options to slide them
  under it; when the finger lifts, the nearest one snaps in. Tapping another option slides
  it in. Once an option has settled in the selector, its value shows in white, centered
  between the selector's end and the screen's edge, and tapping the value acts:
  - `ACTIVE` shows the active gauge; its value opens a page of the gauges.
  - `HOT SWAP` shows the hot swap gauge or `NONE`; its value opens a page of `NONE` and the
    gauges.
  - `SHIFT SHOW` shows `ALL GAUGES`, `TACH ONLY` or `OFF`; its value steps to the next one and
    saves it.
  - `DEMO` shows `ON` or `OFF`; its value turns demo mode on or off.

  The main page shows three of its four options at once, so `DEMO`, the least used, needs a
  drag. `SHIFT SHOW` makes the main page's selector longer, so `COOLANT TEMP` doesn't fit there
  as a value. It fades out at both ends of its space (gone 10 px short of the screen's edge)
  and scrolls back and forth to show its end, holding 1.5 s at each end.

  A gauge page opens with the current choice in the selector and shows `SELECT` beside it.
  Only `SELECT` changes the gauge: it saves the choice and returns to the main menu, which
  then shows the new value (a new active gauge also shows, dimmed, behind the menu). `BACK` at
  the top of a gauge page returns without saving, and `EXIT` at the top of the main menu
  closes it; a tap anywhere above the thin red line under them counts as the header. Taps
  elsewhere do nothing.
  After 15 s without touching the screen the menu closes, saving nothing. Options fade out
  over 35 px as they near the line at the top or the bottom of the list.
- **Double-tap the gauge** (two taps within 0.5 s) to switch between the active gauge and the
  hot swap gauge, and again to switch back. It does nothing while no hot swap gauge is chosen,
  or when it is the active gauge. A single tap does nothing.
- **Demo mode** sweeps the gauge on screen from minimum to maximum and back every 30 s,
  starting again from the bottom when the gauge changes. A gold disc with a `D` shows below the
  gauge's name while it is on. Demo always starts off at power-up.
- The active gauge, the hot swap choice and `SHIFT SHOW` are remembered across power cycles;
  power-up always shows the active gauge. A double-tap switch isn't saved.
- With no reading (ADC missing, open or shorted sensor, or no valid frame on the CAN bus for
  500 ms for RPM or MAP, 1 s for intake air temperature, or 2 s for coolant or barometric
  pressure) the readout shows `- -` and the segments go dark. On the 1.75" a shorted oil
  sensor reads as very hot instead (see its section).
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
[Tachometer, coolant and intake air temperature, and boost](#tachometer-coolant-and-intake-air-temperature-and-boost-can-bus)):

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
  QSPI (80 MHz, four data lines). The CPU packs the pixels (high byte first, two at a time)
  into one half of an internal-RAM buffer while the DMA sends the other half.
  - Each update starts on the panel's tearing-effect (TE) signal, at the start of its
    blanking, so small updates finish before the scan reaches them and never tear. An update
    that takes longer than a refresh (a gauge change, a pixel shift move) can tear for one
    refresh (17 ms). If TE doesn't come within 25 ms the update goes out anyway; the log counts
    these as TE misses.
  - 64-byte data cache lines (`.cargo/config.toml`; esp-hal's default is 32) speed the long
    runs of PSRAM pixels that drawing and packing read and write. Nothing on this board DMAs
    to or from PSRAM, so nothing depends on the line size.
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

### Tachometer, coolant and intake air temperature, and boost (CAN bus)

The tach, coolant, intake air and boost gauges read the MX-5 ND's high-speed CAN bus
(500 kbit/s), using the ESP32-S3's built-in CAN controller (TWAI) and an external 3.3 V CAN
transceiver. The controller's hardware filter passes these five frames. Its two halves each
match a group of them under a mask (RPM, coolant and barometric pressure in one; MAP and intake
air temperature in the other), so they also pass other IDs that differ from a group only where
the group differs (144 of the 2048 IDs in all, some of them busy); the decoders drop those:

| Signal | Frame | Bytes | Encoding |
|---|---|---|---|
| Engine RPM | **0x202** | 0–1, big-endian | quarter-RPM units |
| Coolant temperature | **0x420** | 0 | °C + 40, unsigned (the standard OBD-II encoding) |
| Intake air temperature | **0x4FA** | 4 | °C + 40, unsigned; 0xFF is invalid. Sensor No. 1, in the MAF housing (after the intercooler on this car) |
| Manifold absolute pressure | **0x0FD** | 6 | kPa − 2, unsigned; 0xFF is invalid |
| Barometric pressure | **0x166** | low nibble of 4, then 5 (12 bits) | (kPa + 267) × 10, unsigned; outside 50–110 kPa counts as invalid |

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
byte on 2020–2021 ND2s; barometric pressure has no second source. Intake air temperature is in
the same DBC, checked on the bench against intake air temperature sensor No. 1
([#1](https://github.com/berumiya/CAN_DBC_6thGenMazda/issues/1)), and the ND2 repo found it
tracks the OBD-II reading within 1 °C. Sensor No. 2, in the manifold after the throttle, isn't
broadcast ([#9](https://github.com/berumiya/CAN_DBC_6thGenMazda/issues/9)). The decoding is in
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

**Checks on the car (intake air):**

1. **Key on after a cold soak** (engine off for some hours). Intake air reads within a few °F
   of the outside air.
2. **The serial log at startup** shows `CAN: receiving intake air temp (0x4fa)`, and its 10 s
   line shows `intake` in °F.
3. **Idle after a hot drive.** The reading climbs as the engine bay heats the charge pipe, then
   falls once the car is moving again.
4. **If it never appears, or sits at one value,** check the MAF connector: sensor No. 1 is in
   the MAF housing. What the engine computer broadcasts with the sensor unplugged hasn't been
   checked.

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

Every 10 s the serial log reports the readings, render timing, full redraws and the panel's own
numbers: late frames on the 2.1"; on the 1.75", windows sent, the slowest update (every window
of one frame, from the TE edge on), the longest wait for TE, and TE misses. It ends with the
slowest whole pass of the frame loop (drawing and presenting a frame) and how much of it was
drawing, and the number of frames, and warns when a pass runs over the 30 fps budget. On the
1.75", a pass that moves the picture for burn-in protection (logged as `pixel shift`, every
90 s) sends the whole screen. In demo mode it also logs each turn of the sweep, about 15 000 ms
apart. Ctrl+C closes the monitor.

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
  - Each frame recomposes only the regions whose segments, shift dots, readout or badge
    changed. A demo sweep touches about 2% of the screen per frame.
  - The lit part of the track is cut out a row at a time, each lit slice adding only its own
    pixels, so the cost follows the lit track's area rather than its bounding box.
  - Shapes are anti-aliased with signed distance functions.
  - A test checks that incremental updates produce exactly the same pixels as a full redraw.
- **Shift light**: the dots are drawn over the face each frame rather than into it, so SHIFT
  SHOW needs no new face. A change redraws only the dots that changed, each in its own small
  rectangle, so the flash costs next to nothing. They sit on the blocks' ring, 12° apart; the
  gauge's name sits high enough that the widest, `INTAKE AIR`, clears the middle pair. A test
  checks that they keep 8 px (at the 480 px design size) from every name, tick number, segment
  and each other, and stay on screen through the pixel shift.
- **Menu**: opening the menu snapshots the dimmed gauge, with the header's line drawn over
  it, into another PSRAM buffer. The selector isn't in the snapshot, because its length
  follows each page's labels. Scroll frames copy from that snapshot and redraw only where
  labels were and now are: the selector there first, then each label from its cached mask,
  turned black where it crosses the selector. Moving between pages, or changing a setting,
  restores from the same snapshot, redrawing only where the old and new page's labels, value,
  header and selector were and are. A new gauge chosen while the menu stays open retakes the
  snapshot, as does a `SHIFT SHOW` step that puts the dots on the gauge or takes them off.

## Adding a board

1. Copy a board folder under `firmware/boards/` whose panel and chips are closest, and rename
   its package.
2. In its `.cargo/config.toml`, set `GAUGE_PANEL_SIZE` (and the flash settings if they
   differ). Update the size check in its `main.rs`.
3. In `main.rs`, set the pins and the power-up order: PSRAM, settings, buses, panel, first
   frame, brightness, then the touch, sensor and CAN tasks and the shared frame loop
   (`gauge_firmware::gauge_loop::run`, given the settings as loaded).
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
