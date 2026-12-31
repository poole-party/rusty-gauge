# Rusty Gauge

Oil temperature, boost, tachometer, coolant temperature, intake air temperature and mixture
(air-fuel ratio) gauges in Rust, for two round Waveshare boards with a built-in ESP32-S3:

- [**ESP32-S3-Touch-LCD-2.1**](https://www.waveshare.com/wiki/ESP32-S3-Touch-LCD-2.1): 480×480
  round IPS panel (ST7701S over 16-bit RGB), CST820 touch.
- [**ESP32-S3-Touch-AMOLED-1.75**](https://www.waveshare.com/esp32-s3-touch-amoled-1.75.htm):
  466×466 round AMOLED panel (CO5300 over QSPI), CST9217 touch. Its cover glass is Ø49 mm,
  so it fits a standard **52 mm gauge pod**, which the 2.1" (Ø75 mm) doesn't.

Both run the same gauges from the same code; each board has a small crate of its own with its
pins, power-up order and panel size.

A small ESP32-C6 board, the **hub**, sits between the car and the displays. It forwards the
car's frames the gauges use onto a CAN bus of its own, reads the oil temperature probe, and asks
the engine computer for the mixture while a display shows that gauge (see [System](#system)). A
display wired for the car's bus, with the [power-up hold](#transceivers), also works plugged
straight into the car, without the oil temperature and the mixture. One wired for the hub must
never be plugged into the car.

![Simulator screens: the oil, coolant, intake air, boost, tach and mixture gauges near the top of their scales (the mixture's marker at 14.7), then the menu's main and hot swap pages, and its brightness page at 75%](docs/screens.png)

## What it does

- One gauge at a time, full screen: **oil temp** (120–320 °F), **boost** (−15 to +10 psi),
  **coolant** temperature (120–270 °F), **tach** (0–8000 RPM), **intake air** temperature
  (30–180 °F) or **mixture** (10–20 AFR, `AFM` in the menu). Boost, coolant, RPM and intake
  air temperature are read from the car's CAN bus. The oil temperature comes from an analog
  probe on the hub, and the mixture from the engine computer, which the hub polls for it; both
  reach the displays in the hub's own frames.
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
  - **Mixture**: a single segment, the marker, lights where the reading falls instead of a
    bar, since what matters is where the mixture sits between rich and lean. Azure below
    11 AFR (very rich), green from 11 (the power range, where boost targets sit), white from
    13 (cruise, with stoichiometric 14.7 just left of the top of the arc), gold from 16
    (lean). Each segment is 1/3 AFR, so every threshold falls on a segment boundary. Readings
    off the scale park the marker on its first or last segment: fuel cut on every lift reads
    about 29.4 and shows gold on the last. There is no red zone, since fuel cut is the lean
    reading seen most and it is harmless. The readout shows the exact value (`14.7`, `29.4`).
    Nothing is smoothed: in closed loop the marker may hop between neighboring segments, and
    smoothing enough to hide that would hide a brief lean spike too.
  - **Lean under boost**: while the mixture is leaner than 12.0 AFR with more than 1.0 psi of
    boost, every segment but the marker lights red. It comes on at once and stays 500 ms
    after the condition clears, so it can't flicker at its threshold.

  The thresholds are constants in `gauge-core/src/gauges.rs` (`OIL_*_F`, `COOLANT_*_F`,
  `TACH_SHIFT_RPM`, `TACH_REDLINE_RPM`, `INTAKE_*_F` and `MIXTURE_*_AFR`), and the lean
  warning's in `gauge-core/src/mixture.rs` (`LEAN_AFR`, `LEAN_BOOST_PSI` and `LEAN_HOLD_MS`).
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
  option. Drag the options to slide them under it; when the finger lifts, the nearest one
  snaps in. Tapping another option slides it in. Once an option has settled in the selector,
  its value shows in white, centered between the selector's end and the screen's edge, and
  tapping the value acts:
  - `ACTIVE` shows the active gauge; its value opens a page of the gauges.
  - `HOT SWAP` shows the hot swap gauge or `NONE`; its value opens a page of `NONE` and the
    gauges.
  - `BRIGHTNESS` shows the display's brightness, e.g. `60%`; its value opens the
    [brightness page](#brightness).
  - `AUTO DIM` shows the brightness while the headlights are on, e.g. `30%`; its value opens the
    [auto dim page](#auto-dim).
  - `SHIFT SHOW` shows `ALL GAUGES`, `TACH ONLY` or `OFF`; its value steps to the next one and
    saves it.
  - `DEMO` shows `ON` or `OFF`; its value turns demo mode on or off.

  The main page shows three of its six options at once, so `AUTO DIM`, `SHIFT SHOW` and `DEMO`,
  the least used, need a drag. `BRIGHTNESS` makes the main page's selector longer, so
  `COOLANT TEMP` and `TACHOMETER` don't fit there as values. They fade out at both ends of their
  space (gone 10 px short of the screen's edge) and scroll back and forth to show their ends,
  holding 1.5 s at each end.

  A gauge page opens with the current choice in the selector and shows `SELECT` beside it.
  Only `SELECT` changes the gauge: it saves the choice and returns to the main menu, which
  then shows the new value (a new active gauge also shows, dimmed, behind the menu). `BACK` at
  the top of a gauge page returns without saving, and `EXIT` at the top of the main menu
  closes it; a tap anywhere above the thin red line under them counts as the header. Taps
  elsewhere do nothing.
  After 15 s without touching the screen the menu closes, saving nothing. Options fade out
  over 35 px as they near the line at the top or the bottom of the list.
- <a id="brightness"></a>**The brightness page** has the same `BACK` as the others, but its
  selector is a slider that ends at the level: empty at 0%, right across the screen at 100%.
  - Drag the slider, or touch it anywhere, to set the level in steps of 5%. `−` and `+` below it
    change the level by 1%, and repeat while held. The display follows at once.
  - `SAVE` saves the level and returns to the main menu. After `BACK`, or if the menu times out,
    nothing is saved and the display goes back to the brightness it had.
  - 0% is the dimmest the display goes, not off. The levels are spread evenly from there up to
    all the panel can do.
  - On the 1.75", whose AMOLED can burn in, `BURN IN RISK WITH LONG TERM USE AT THIS BRIGHTNESS
    LEVEL` shows under `SAVE` while the level is above 60%. The 2.1" is an LCD, which doesn't
    burn in, so it never shows the warning.
  - Until a level is saved, the 1.75" runs at 60% and the 2.1" at 85%.
- <a id="auto-dim"></a>**The auto dim page** sets the level the display dims to while the
  headlights are on. It works like the brightness page, with these differences:
  - It goes no higher than the standard level, the one on the brightness page. A level sits at
    the same place on both pages, so here the grey track ends where the standard level is.
    Setting the two the same turns dimming off.
  - The display shows the level being set even with the headlights off, just as the brightness
    page shows its own with them on.
  - Saving a standard level below the dimmed one brings the dimmed one down to it. Raising the
    standard level again leaves the dimmed one where it is.
  - Until a level is saved it is 30%, or the standard level if that is lower.
- **The headlights** are on with the low or the high beams, switched by hand or by `AUTO`; the
  parking lamps alone don't count. The display follows once they have been on, or off, for 1 s,
  so flashing the high beams by day doesn't dim it. If the car's lights frame stops, the display
  stays as it was, rather than turn up at night. It starts at the standard level and dims with the
  first frame, so it is briefly bright when started at night: behind the hub, until the display
  bus comes up.
- **Double-tap the gauge** (two taps within 0.5 s) to switch between the active gauge and the
  hot swap gauge, and again to switch back. It does nothing while no hot swap gauge is chosen,
  or when it is the active gauge. A single tap does nothing.
- **Demo mode** sweeps the gauge on screen from minimum to maximum and back every 30 s,
  starting again from the bottom when the gauge changes. A gold disc with a `D` shows below the
  gauge's name while it is on. On the mixture gauge the lean warning shows for 2 s at the lean
  end of each sweep (14 s to 16 s into it), whatever the readings. Demo always starts off at
  power-up, and a display in demo mode never asks the hub for the mixture.
- The active gauge, the hot swap choice, `SHIFT SHOW` and both brightness levels are remembered
  across power cycles; power-up always shows the active gauge. A double-tap switch isn't saved.
- With no reading the readout shows `- -` and the segments go dark: no valid frame on the CAN
  bus for 500 ms for RPM or MAP, 1 s for intake air temperature, or 2 s for coolant or
  barometric pressure; for the oil temperature and the mixture, no hub, or no value from it
  for 500 ms (an open probe, the hub's ADC not answering, the mixture not being polled). A
  shorted oil probe reads as very hot instead (see [the hub](#the-hub-esp32-c6-zero-b)).
- On the AMOLED board the picture moves by up to 2 px every 90 s against burn-in.

## System

```
 car's HS-CAN (OBD-II 6/14)            display bus (the hub's own, 500 kbit/s)
 ──────────────┬─────────────           ──┬────────────┬────────────┬──[120 Ω]
               │                          │            │            │
          ┌────┴──────┐  ┌──────────┐  ┌──┴───────┐    │            │
          │ SN65HVD230│  │  hub     │  │SN65HVD230│  display 1   display 2 ...
          │ (car)     ├──┤ C6-Zero-B├──┤ (display)│  (no 120 Ω)  (no 120 Ω)
          └───────────┘  └────┬─────┘  │ + 120 Ω  │
                              │        └──────────┘
             oil temp probe ──┘  (oil pressure, tire radio: reserved)
```

![The car's bus to the hub, and the hub's display bus to the displays, terminated at the hub and at its far end](docs/system-wiring.svg)

- **The car's bus** (high-speed CAN at the OBD-II port, pins 6 and 14, 500 kbit/s) reaches only
  the hub's car port. The hub listens to it and forwards the six frames the displays decode
  onto the display bus unchanged (same IDs, same bytes). While a display shows the mixture
  gauge it also asks the engine computer for the mixture: the only frames this project puts on
  the car's bus (see [Who transmits, and when](#who-transmits-and-when)).
- **The display bus** is the hub's own, at 500 kbit/s like the car's, so a display never
  changes speed. It carries the forwarded car frames, the hub's heartbeat and engine readings
  (oil temperature and mixture), and the displays' requests for the mixture
  ([its frames](#the-display-bus)).
  - It is a daisy chain with short stubs, **terminated at both ends**: at the hub, whose
    display-side transceiver module keeps its 120 Ω, and at the far end, with a 120 Ω across
    CAN-H and CAN-L in the last connector or a plug. Never inside a display: the car's bus is
    already terminated too.
  - The cable carries CAN-H and CAN-L (twisted together) and GND, and can carry the displays'
    5 V from their own converter. The hub has no 5 V output.
  - Use different connectors for the hub's car and display ports, so they can't be swapped.
    The hub also checks: its display port transmits nothing until it has listened and heard
    none of the car's frames.
- **A display works on either bus with the same firmware, but not the same wiring.** The car's
  bus needs the [power-up hold](#transceivers) on the display's transceiver. **Never plug a
  display wired for the hub, which has no hold, into the car:** its boot output would reach the
  car's bus at every key-on, before the firmware runs. On the display bus a display shows all
  six gauges. Plugged straight into the car's OBD-II port, it shows the tach, boost, coolant and
  intake air; the oil temperature and the mixture show `- -`, and its firmware never transmits,
  since it waits for the hub's heartbeat, which the car never sends.
- Any number of displays can share the display bus, each showing any gauge. Two showing the
  mixture at once both ask for it with the same bytes, so their requests can't collide.

## Repository layout

| Path | What |
|---|---|
| `gauge-core/` | `no_std` library with all the logic: sensor math, CAN decoding, the display bus's frames and the rules for when a display or the hub may transmit, gauge definitions, renderer, menu, app state machine, pixel-shift schedule, touch-frame decoding. Unit-tested on the host. |
| `gauge-core/build.rs` | Rasterizes Science Gothic (variable font, chosen weight and width) into 4-bit glyph atlases at build time, for the panel size being built. |
| `sim/` | Desktop simulator. Renders screens with the same code to `sim/out/<width>x<height>/`. |
| `firmware/` | ESP32 firmware (esp-hal 1.2, esp-rtos and embassy) for the displays (ESP32-S3) and the hub (ESP32-C6). Its own Cargo workspace, built with the `esp` toolchain. |
| `firmware/common/` | The displays' shared firmware library: the frame loop, the CAN and touch tasks, settings, and chip drivers (ST7701 and its RGB stream, CO5300, CST820, CST9217, TCA9554). |
| `firmware/boards/lcd-2-1/` | The 2.1" board: its pins, power-up order, panel size and build settings. |
| `firmware/boards/amoled-1-75/` | The 1.75" AMOLED board, likewise. |
| `firmware/hub/` | The hub (ESP32-C6): its car side, display side and oil temperature probe. It uses gauge-core, not `firmware/common/`. |
| `tools/bench/` | Python scripts that play the car or the hub on a USB-CAN adapter, for [bench testing](#bench-testing). |
| `assets/fonts/` | Science Gothic and its license (SIL OFL 1.1). |

## Boards

### Waveshare ESP32-S3-Touch-LCD-2.1

**CAN, all on J10** (the 4-pin UART connector). The transceiver module is described under
[Transceivers](#transceivers). **Behind the hub**, on its display bus:

| J10 pin | Connect to |
|---|---|
| 1 (UART_RXD, GPIO44) | transceiver R (RXD) |
| 2 (UART_TXD, GPIO43) | transceiver D (TXD), with a 4.7 kΩ pull-up from D to 3V3 |
| 3 (3V3) | transceiver VCC and the pull-up |
| 4 (GND) | transceiver GND |

![SN65HVD230 CAN transceiver wired to the 2.1" board's J10, behind the hub on its display bus](docs/can-wiring-hub.svg)

**Straight on the car's bus** (no hub, so no oil temperature or mixture), the transceiver also
needs its [power-up hold](#transceivers): a TPS3840 with its VDD and MR on J10's 3V3, its GND
and its 6.8 µF CT capacitor on J10's GND, and its output on the module's Rs wire.

![SN65HVD230 CAN transceiver and TPS3840 power-up hold wired to the 2.1" board's J10, straight on the car's bus](docs/can-wiring.svg)

- **In the car, power the board through J9 pin 2 (USB_5V), not its USB-C port.** The board's
  FSUSB42 switch connects GPIO43 and GPIO44 to J10 only while the CH343P USB-C port (J2) has
  no power: on USB-C power the gauge hears no CAN at all.
- GPIO43 is UART0's transmit pin, and the boot ROM prints on it after every reset. Behind the
  hub that text reaches only the display bus (see [the power-up hold](#transceivers) for what
  it costs there). On the car's bus the power-up hold keeps it off after a power-on or
  brown-out reset only: a reset with the power held prints it while Rs is already low. The car build's
  watchdogs are off and a panic halts, which leaves the EN button (don't press it with the
  display on the car's bus) and, rarely, the chip's clock-glitch reset, which the bootloader
  turns on and esp-hal leaves on. Right after start-up GPIO43 comes off UART0 and stays a
  plain input, the pull-up holding D recessive, until the CAN task asks the hub for the
  mixture. So a car build logs nothing.
- **Never install a `uart-log` build in the car.** The `uart-log` feature (which `scroll-bench`
  turns on) leaves GPIO43 on UART0 for the log. The CAN task then gets no transmit pin, so the
  build never sends a CAN frame (the mixture shows `- -`), but the log text itself goes out on
  D, onto the bus, whenever J10 is connected, which is whenever the board runs on J9 power. A
  guard limits that: the first CAN frame the board receives means J10 is on a bus, and the CAN
  task takes GPIO43 off UART0 at once, a plain input with D held recessive; the log goes
  nowhere after that. With the transceiver's power-up hold, a bus already talking at power-up
  delivers its first frame during the hold, so no log text reaches it; a bus that wakes only
  after the hold (about 4 s) gets the log until its first frame, which the guard can't prevent.
  Without the hold (wired for the hub), the boot text and the log reach the display bus until
  the hub's first frame, which comes only once the engine computer talks. On USB-C
  power the log goes to the CH343P instead and J10 is cut off, so the display receives no CAN
  either and the guard never trips. `uart-log` is for bench work with no CAN, such as
  `scroll-bench`; for log checks that involve the hub or the car, use the 1.75", whose log stays
  on USB.
- The ADS1115 and its oil temperature input are gone: the probe is on the hub. The I2C bus
  (SDA GPIO15, SCL GPIO7) carries the touch controller (0x15), the I/O expander (0x20), the
  RTC (0x51) and the IMU (0x6B).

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

**CAN, on the 8-pin header.** The transceiver module is described under
[Transceivers](#transceivers). **Behind the hub**, on its display bus:

| Header pin | Connect to |
|---|---|
| 5 (U0RXD, GPIO44, marked RXD) | transceiver R (RXD) |
| 7 (GPIO17) | transceiver D (TXD), with a 4.7 kΩ pull-up from D to 3V3 |
| 3V3 | transceiver VCC and the pull-up |
| GND | transceiver GND |

![SN65HVD230 CAN transceiver wired to the 1.75" board's 8-pin header, behind the hub on its display bus](docs/amoled-1-75-can-wiring-hub.svg)

**Straight on the car's bus** (no hub, so no oil temperature or mixture), the transceiver also
needs its [power-up hold](#transceivers): a TPS3840 with its VDD and MR on the header's 3V3,
its GND and its 6.8 µF CT capacitor on the header's GND, and its output on the module's Rs wire.

![SN65HVD230 CAN transceiver and TPS3840 power-up hold wired to the 1.75" board's 8-pin header, straight on the car's bus](docs/amoled-1-75-can-wiring.svg)

- GPIO17 drives low for about 60 µs at power-up (ESP32-S3 datasheet, Table 2-2). On the car's
  bus the power-up hold keeps that off it; behind the hub it can spoil a frame on the display
  bus (see [the power-up hold](#transceivers)). After that it stays a plain input, the
  pull-up holding D recessive, until the CAN task asks the hub for the mixture. Not GPIO18:
  the GPS version's GPS module drives it. Leave the header's GPIO43 (TXD) unconnected: the boot
  ROM prints on it.
- The log stays on USB, so this is the board for log checks with the hub or in the car.
- The oil temperature probe and its GPIO16 wiring are gone: the probe is on the hub.
- The board starts by itself when 5 V appears, with the AXP2101 power chip at its defaults.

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
  - **Brightness**: 60% until another level is saved from the menu, which warns above that.
    Wear rises with brightness, so use the lowest that reads well in daylight. The defaults and
    the panel's level at 0% are in `DISPLAY` in `firmware/boards/amoled-1-75/src/main.rs`.
- **Touch**: the CST9217's axes run opposite to the panel's, so the board mirrors both. If the
  controller stops answering (for example after a brown-out while the engine cranks), it is
  reset after five failed reads.

### The hub: ESP32-C6-Zero-B

**The board** is a KLAYERS "ESP32-C6 Mini Dev Board Type B, 5~36V" (part ZL-ESP32-C6-Zero B),
whose part number matches Waveshare's **ESP32-C6-Zero-B**: an ESP32-C6FH8 (8 MB flash in the
package, no PSRAM), USB-C on the chip's own USB, and a 5–36 V buck regulator, so it runs
straight off the car's switched 12 V. Everything here comes from
[Waveshare's schematic](https://files.waveshare.com/wiki/ESP32-C6-Zero-B/ESP32-C6-Zero-B.pdf)
for that board, and the KLAYERS board is a clone: before wiring, check its silkscreen against
the table below, and the pins the hub uses (GPIO0, 3, 16, 17, 21 and 22) by continuity.

The edge headers run, in order: HV_VCC, GND, 3V3, IO0–IO5, IO22, IO21, IO20, IO19, IO18, IO15,
IO14, RX (IO17), TX (IO16, through a 499 Ω series resistor). Pads on the back: IO6, IO23, and
IO7, IO8, IO9 and USB D+/D−, which the board uses itself (IO7 switches the antenna, IO8 drives
an RGB LED and IO9 is the BOOT button).

| GPIO | Use | Connect to |
|---|---|---|
| 0 | oil temperature (ADC1_CH0) | the probe from 3V3; 4.7 kΩ and 100 nF to GND |
| 3 | car transceiver Rs | the car-side module's Rs wire, with a 1 kΩ pull-up to 3V3 |
| 22 | car CAN RX | car-side transceiver R |
| 21 | car CAN TX | car-side transceiver D, with a 4.7 kΩ pull-up to 3V3 |
| 17 (RX) | display CAN RX | display-side transceiver R |
| 16 (TX) | display CAN TX | display-side transceiver D (the board's 499 Ω in series is harmless at 500 kbit/s) |
| 1 | oil pressure (ADC1_CH1) | reserved |
| 18 / 19 / 20 | SPI MOSI / SCK / MISO | reserved for the tire pressure radio |
| 15 / 14 | the radio's chip select / interrupt | reserved |
| 2, 4, 5 | spare, ADC-capable | 4 and 5 are SDIO-timing strapping pins, harmless |
| pads 6, 23 | spare | 6 is ADC-capable |

The frames have room reserved for those inputs too: bytes 4–5 of the engine frame (oil
pressure), and IDs 0x604 and 0x606 (tire pressures).

![The hub's pins, its car-side and display-side transceivers, the oil temperature divider and its fused 12 V supply](docs/hub-wiring.svg)

**Car side.** A transceiver module with [the Rs wire](#transceivers) added: R to GPIO22, D to
GPIO21 with its pull-up, the Rs wire to GPIO3 with a **1 kΩ** pull-up to 3V3, CAN-H and CAN-L
to OBD-II pins 6 and 14, ground to the car. **Remove the module's 120 Ω**: the car's bus is
already terminated.

- Against the module's 10 kΩ from Rs to ground, the 1 kΩ pull-up holds Rs at about 3.0 V
  whenever GPIO3 isn't driving it, above the SN65HVD230's 2.48 V (0.75 × 3.3 V) standby
  threshold: the driver is off and the receiver still works. A 10 kΩ pull-up would only reach
  1.65 V, which is high-speed mode, and the lock would silently fail. GPIO3 drives Rs low
  (about 3.3 mA) only while polling the mixture.
- Outside polling, two locks keep the hub off the car's bus: the controller is listen-only with
  no transmit pin, and the transceiver is in standby, from power-up through boot, any reset and
  idle running.
- **A panic** releases Rs before anything else: esp-backtrace's `custom-pre-backtrace` hook
  turns GPIO3's output off, the pull-up puts the transceiver in standby, and the halted hub
  can't acknowledge frames or send error frames on the car's bus. The watchdog (next) then
  restarts it.
- **A hang without a panic** restarts the hub within about 1 s. The car task enables TIMG1's
  watchdog with a 1 s timeout and is the only code that feeds it, once per pass of its loop:
  at least every 10 ms, even with the car's bus silent. A task that runs without yielding, or
  a car task stuck anywhere, stops the feed, and the watchdog resets everything outside the
  chip's low-power system (a core reset): TWAI0 is reset, GPIO3's output goes off and the
  pull-up puts Rs high, and the hub boots again, logging `hub: restarted by the watchdog`. The
  display bus then goes quiet for about 1.5 s while the hub's display port listens first again
  (the C6's boot text reaches it, as after any reset), and the displays find the hub again by
  themselves. The RTC watchdog isn't used: flashing over USB resets only the core, which would
  leave it running, and espflash doesn't turn it off on the C6.

**Display side.** An unmodified module: R to GPIO17, D to GPIO16, and it **keeps its 120 Ω**,
the display bus's termination at this end. Its Rs stays on the module's 10 kΩ to ground (slope
control, fine on a short bus). GPIO16 is UART0's transmit pin, so the C6's boot ROM text
reaches only the display bus, where the displays only listen. The firmware then takes GPIO16
off UART0 and keeps it an input with the chip's pull-up (this side has no pull-up resistor)
until the display bus comes up. The hub logs over USB only, never over UART0.

**Oil temperature.** The probe and its divider (more in
[Wiring the oil temperature probe](#wiring-the-oil-temperature-probe)): the probe from 3V3 to
GPIO0, 4.7 kΩ from GPIO0 to GND, plus **100 nF** from GPIO0 to GND (Espressif measures its ADC
figures with one). ADC1 reads it at 11 dB attenuation, good to about 3.1 V, with eFuse
calibration: 16 conversions averaged every 50 ms, then smoothed with a 1 s time constant. The
3V3 rail isn't measured; 3.30 V is assumed. A shorted probe puts the whole rail on GPIO0; the
conversion caps it, so it reads as very hot oil rather than `- -`. An open probe reads 0 V and
shows `- -`, as does an ADC that stops answering (logged as `oil: ADC not answering; no oil
temperature`).

**Power.** HV_VCC from **switched 12 V** (on with the ignition, like the displays) through a
**1 A inline fuse**, ground to the car. The board's own protection is all there is: a B5819W
Schottky diode against reverse polarity and an SMF36CA bidirectional TVS (36 V standoff) ahead
of its SY8301 buck regulator (rated 4.5–40 V in, straight to 3V3, 1 A). Cars whose alternators
suppress load dump typically hold it near 35 V for a few hundred milliseconds, inside the
board's 36 V and its regulator's 40 V. An extra TVS such as an SMBJ24A starts conducting
around 27 V, so a real load dump would overheat it (it fails short and blows the fuse). For
more margin, power the hub from the displays' 5 V converter instead: HV_VCC accepts 5 V. USB-C
feeds the same node through its own diode. There is no 5 V output.

**The log** is on the USB-C port (USB Serial/JTAG). At start-up it shows `hub starting`, then,
once the car's RPM frame is heard, `hub: car heard; display port listening for 1000 ms` and
`hub: display bus up`. Every 10 s a line gives totals since power-up (car frames queued for
the display bus, dropped from the full queue, and sent; the display port's state and its send
failures; the polling state with requests sent, mixture replies, other testers' replies and
transmit failures) and the oil temperature and AFR:

```
hub: forwarded 61210 dropped 0 sent 61210; display port Transmitting (send failures 0); poll Polling (requests 412, mixture replies 412, other replies 0, transmit failures 0); oil Some(203.38612) F; AFR Some(14.707178)
```

Building and flashing are under [Firmware](#firmware).

## CAN bus

The displays and both sides of the hub use their chip's built-in CAN controller (TWAI) at
500 kbit/s, each through an external 3.3 V transceiver. The frame layouts, the decoding and
every rule for transmitting are in gauge-core, with host tests (`can.rs`, `link.rs`, `obd.rs`
and `hub.rs`); the drivers are `firmware/common/src/can.rs` for the displays and
`firmware/hub/src/car.rs` and `display.rs` for the hub.

### The car's frames

The tach, coolant, intake air and boost gauges read these frames from the MX-5 ND's
high-speed CAN bus, straight from the car or forwarded by the hub, and `AUTO DIM` the lights
frame. A display's hardware filter passes them and the hub's frames. Its two halves each match a
group of them under a mask (RPM, coolant, barometric pressure and the hub's 0x600 and 0x602 in
one; MAP, intake air temperature and the lights in the other), so they also pass other IDs that
differ from a group only where the group differs (192 of the 2048 IDs in all, some of them
busy); the decoders drop those. The hub's car-side filter passes the same six and 0x7E8 (128 IDs
in one half, 512 in the other). The mixture isn't broadcast: the hub polls for it
([below](#the-mixture-obd-ii-pid-0x34)).

| Signal | Frame | Bytes | Encoding |
|---|---|---|---|
| Engine RPM | **0x202** | 0–1, big-endian | quarter-RPM units |
| Coolant temperature | **0x420** | 0 | °C + 40, unsigned (the standard OBD-II encoding) |
| Intake air temperature | **0x4FA** | 4 | °C + 40, unsigned; 0xFF is invalid. Sensor No. 1, in the MAF housing (after the intercooler on this car) |
| Manifold absolute pressure | **0x0FD** | 6 | kPa − 2, unsigned; 0xFF is invalid |
| Barometric pressure | **0x166** | low nibble of 4, then 5 (12 bits) | (kPa + 267) × 10, unsigned; outside 50–110 kPa counts as invalid |
| Headlights | **0x09A** | high nibble of 0 | 0 off, 2 parking lamps, 3 low beams, 12 high beams; on with bit 4, 6 or 7 of the byte |
| Air-fuel ratio (polled by the hub) | **0x7E8**, the reply to `02 01 34` on 0x7E0 | 3–4 (A, B) | λ = (A·256 + B)·2/65536; AFR = λ × 14.7 |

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
broadcast ([#9](https://github.com/berumiya/CAN_DBC_6thGenMazda/issues/9)). The headlights' codes
were seen on a 2015 ND1, a Japanese 1.5 L
([takakka/CAN_DBC_MAZDA_MX-5_2015](https://github.com/takakka/CAN_DBC_MAZDA_MX-5_2015)); the ND
DBC lists the same four, and opendbc has the same bits as its low and high beam fields. No source
is a US car, so [check it on yours](#checks-on-the-car). The decoding is in
`gauge-core/src/can.rs`.

### The display bus

| ID | Sender | Frame | Rate |
|---|---|---|---|
| **0x600** | hub | heartbeat | every 100 ms |
| **0x602** | hub | engine readings | every 50 ms |
| 0x604, 0x606 | hub | reserved: tire pressures | — |
| **0x620** | display | mixture request | every 100 ms while asking |
| 0x202, 0x420, 0x0FD, 0x166, 0x4FA, 0x09A | the car, through the hub | the displays' frames, as the car sent them | as the car sends them |

None of the hub's IDs appears among the 247 IDs in any Mazda source collected (takakka's and
berumiya's ND DBCs, berumiya's MS-CAN DBC, gitgc's ND2 notes, opendbc's 2017, 2019 and RX-8
DBCs, the Mazda 3 BM list, Ban-Hammer). All are below the diagnostic range (0x700–0x7FF), and
all already pass the displays' first filter group, so its mask didn't change. Multi-byte values
are big-endian, like Mazda's. The layouts are in `gauge-core/src/link.rs`.

- **Heartbeat (0x600)**, 8 bytes: `52 47` ("RG"), the protocol version `01`, a rolling
  counter, a status byte (bit 0: the car's RPM frame is live; bit 1: polling the mixture; for
  logs), then three zero bytes.
- **Engine readings (0x602)**, 8 bytes. Readings past a field's range are clamped short of its
  "no reading" value.

  | Bytes | Value | Unit | No reading |
  |---|---|---|---|
  | 0–1 | oil temperature, signed | 0.1 °F | `7F FF` |
  | 2–3 | air-fuel ratio | 0.01 AFR | `FF FF` |
  | 4–5 | oil pressure (reserved) | 0.1 psi | `FF FF` (always, until built) |
  | 6–7 | reserved | — | `FF FF` |

- **Mixture request (0x620)**, 8 bytes, fixed: `52 47 01 01 00 00 00 00`. Every display sends
  the same bytes, so two requests colliding on the bus are bit-identical and both succeed; no
  per-display IDs are needed.

**The hub is present** to a display after 3 valid heartbeats in a row (ID 0x600, 8 bytes, the
magic and version 1), each within 300 ms of the last, and absent once the last is 1 s old. The
log shows `CAN: hub found (protocol 1)` and `CAN: hub lost`. A heartbeat of another version
logs `CAN: hub speaks protocol N, expected 1` once and counts as no hub. A display takes the
oil temperature and the mixture from 0x602 only while the hub is present, clears them when it
isn't, and drops each 500 ms after its last valid value.

**The car lock.** The display bus only ever carries the forwarded car IDs, the hub's own four
(0x600, 0x602, 0x604 and 0x606) and requests (0x620). A display that receives any other ID
(0x601, 0x603 and 0x605 included), or any extended (29-bit) or remote frame, is on the car's
bus: it never transmits again until power-off, whatever the heartbeat says, and logs `CAN: car
frames seen (0x…); not transmitting` once, with the real identifier (and `extended` or
`remote` for those frames). On an ND1 the display's filter passes 14 such IDs (0x09B, 0x09D–0x09F,
0x200, 0x240, 0x340, 0x342, 0x49C, 0x4D9–0x4DC, 0x4FE), so this is a second lock, independent of the hub's own check. The allowed set comes from the same gauge-core constants as
the hub's list of car IDs to forward (`link::FORWARDED_IDS`).

### The mixture (OBD-II PID 0x34)

The air-fuel ratio isn't broadcast on the ND's high-speed bus: every source checked (the four
ND repos, opendbc's Mazda DBCs, the Mazda 3 BM/BN KCDs and more) lacks it, and berumiya's
issues #9, #10 and #12 found MAF, fuel rail pressure and IAT2 similarly absent ("Need OBD
request"). So the hub polls it, only while a display asks.

- **Request:** a single frame to the engine computer, **0x7E0** (never the broadcast 0x7DF):
  `02 01 34 00 00 00 00 00`, service 01, PID 0x34 (the wide-range oxygen sensor's equivalence
  ratio).
- **Reply** on **0x7E8**: `06 41 34 A B C D`, padded to 8 bytes or not. λ = (A·256 + B)·2/65536
  and AFR = λ × 14.7, gasoline-equivalent. C and D, the sensor's current, aren't used. Any
  other frame on 0x7E8 (another service or PID, a multi-frame reply, a negative response) is
  another tester's.
- **Evidence it works on this car:** OBDb's 2016 MX-5 support list includes 0134, and its test
  data has real 2016 replies, the test vectors in `gauge-core/src/obd.rs` and
  `tools/bench/frames.py`: `7E8 06 41 34 57 A2 7D B4` is λ 0.685 (10.1 AFR), then λ 0.841,
  0.891, 1.993 and 2.000. The last two are the sensor topping out in fuel cut, about 29.3–29.4
  AFR, which the gauge shows as it is.
- The hub puts the AFR in its engine frame in 0.01 steps. It clears to "no reading" 500 ms
  after the last reply, and as soon as the displays stop asking (no request for over 300 ms).

### Who transmits, and when

Every rule here errs toward silence, and lives in gauge-core with tests. **Nothing transmits on
the car's bus except the hub's car side, and only mixture requests.**

**A display** transmits only its mixture request (0x620), every 100 ms, and only while all of
these hold (`link::DisplayLink`):

1. The hub is present (3 valid heartbeats in a row). The car sends no heartbeat, so a display
   plugged into the car never gets this far.
2. No car lock: nothing the display bus never carries has arrived since power-up.
3. The mixture gauge is on screen, menu open or not, and demo mode is off.
4. 8 s have passed since the display booted (`link::POWER_UP_HOLD_MS`), so the transceiver's
   [power-up hold](#transceivers), on a display wired with one, is over. So even with the mixture gauge up from power-up, the
   mixture shows `- -` for about the first 8 s.
5. No request has failed since the gauge came up, or since the hub last came back after going
   missing. A request that is aborted (no acknowledgment), ends in bus-off or isn't out within
   50 ms logs `CAN: transmit failed; is the transceiver's D wired to GPIO17?` (GPIO43 on the
   2.1") and stops requests until the mixture gauge leaves the screen and comes back. The one
   exception is a failure with no valid heartbeat after it: the hub had already gone silent
   (it rebooted or browned out), so when the display declares it lost, 1 s after its last
   heartbeat, the failure is cleared, and requests start again once the hub is found (3
   heartbeats) under every other rule here. A miswired D keeps the failure: the heartbeats go
   on, so the hub is never lost.

Then the controller runs in normal mode (`CAN: requesting the mixture (normal mode)`), where
each request needs an acknowledgment. The hub gives it: its display-side controller, in
self-test mode, doesn't require acknowledgments but still gives them. Otherwise the controller
runs listen-only (`CAN: listen-only`), never sending even an acknowledgment, with the transmit
pin a plain input and the 4.7 kΩ pull-up holding D recessive (the chip's own pull-up is on too,
a second one if the resistor is missing; the hub's GPIO21 gets the same). esp-hal's TWAI driver
never lets go of the pin, not even when dropped, so the firmware takes it back after every
spell in normal mode.

**The hub's car side** transmits only mixture requests to 0x7E0, one every 50 ms, each awaited
for up to 50 ms, and only while all of these hold (`hub::Poller`):

1. A display's request arrived within the last 300 ms. Requests count only once the hub's
   display port is up. Nobody looking at the gauge means nobody needs the traffic.
2. The RPM frame is live (a valid 0x202 within 500 ms). A quiet engine computer is asleep or
   off (key off, or a reflash), and a request could keep it awake or wake it.
3. No other tester for 10 s: no reply on 0x7E8 other than a mixture reply in the last 10 s. A
   scan tool or a tuner's datalog and the hub would collide on every request, and their session
   matters more than the gauge. None seen since power-up counts as quiet: by the time any
   display can ask, the car port has listened for at least about 1.2 s (the display port's 1 s
   of listening first, then 3 heartbeats).
4. No transmit failure since requests last started. A request that is aborted, ends in bus-off
   or isn't out within 50 ms logs `hub: mixture request failed (…); is the car transceiver's D
   wired to GPIO21 and Rs to GPIO3?` and stops polling until the requests pause for over 300 ms
   and start again, which is the gauge leaving the screen and coming back.

While they hold, Rs goes low first and, 1 ms later, the controller is rebuilt in normal mode.
When any stops, the controller is rebuilt listen-only and GPIO21 made a plain input, then Rs
goes high. The log shows `hub: polling the mixture`, and `hub: not polling (…)` with the
reason: `no request`, `EngineQuiet`, `Tester` or `TransmitFailed`.

**The hub's display side** transmits on the display bus only, and only once it has shown it
isn't wired to the car's bus (`hub::DisplayPort`):

- It starts listen-only and transmits nothing until the car port hears the RPM frame, then
  listens for 1 s more while the car port goes on hearing it. Waiting for the car first means a
  hub powered before the engine computer talks can't hear nothing and pass. So the display bus
  stays silent (no heartbeat, no oil temperature) until the engine computer talks, within
  moments of turning the key.
- Its filter passes only the request (0x620) and the RPM frame. A frame with any other ID, or an
  extended or remote frame, then or at any time later, means the port is on the car's bus: it
  logs `hub: display port sees the car's frames; check the wiring (heard 0x…)` once, goes back
  to listen-only if it was sending, and never transmits again until power-off.
- Otherwise it is rebuilt in self-test mode, which sends without needing an acknowledgment, so
  the hub runs the same with no display listening, and logs `hub: display bus up`. Every frame
  goes out with a plain transmission request, never self-reception, so the port never hears
  the RPM frame it forwards (which would refuse it).
- Forwarded frames wait in a queue of 32 that drops the oldest when full. A send that fails or
  isn't out within 10 ms is counted and logged once (`hub: display bus send failed (…)`) until
  one goes out again, and sending goes on: this bus is the hub's own. A bus-off is recovered
  in place.

### Transceivers

Every CAN connection uses a transceiver that runs on 3.3 V, such as an **SN65HVD230** module.
Modules often label R and D as CRX and CTX; with a bare chip, add 0.1 µF from VCC to GND. The
modules' header has only 3V3, GND, CTX and CRX, so the ones that need Rs get a wire added.

| Transceiver | A display | The hub's car side | The hub's display side |
|---|---|---|---|
| VCC / GND | the board's 3V3 / GND | 3V3 / GND | 3V3 / GND |
| R (RXD) | GPIO44 | GPIO22 | GPIO17 |
| D (TXD) | the board's transmit pin, with a 4.7 kΩ pull-up to 3V3 | GPIO21, with a 4.7 kΩ pull-up to 3V3 | GPIO16 |
| Rs (pin 8) | behind the hub: as built, the module's 10 kΩ to GND; on the car's bus: the Rs wire, to the TPS3840's output | the Rs wire, to GPIO3 with a 1 kΩ pull-up to 3V3 | as built: the module's 10 kΩ to GND |
| CAN-H / CAN-L | the display bus, or OBD-II pins 6 / 14 | OBD-II pins 6 / 14 | the display bus |
| 120 Ω termination | remove | remove | keep |

Power the displays from switched 12 V through a buck converter, not the OBD port's always-on
pin 16, or they will drain the battery. Their grounds and the hub's go to the car's ground; a
display plugged into the OBD-II port also grounds to its pins 4 and 5 (chassis and signal
ground).

**The Rs wire** (a module modification, for the hub's car side and a display on the car's bus;
not for the hub's display side or a display behind the hub). The module's 10 kΩ is believed to pull Rs to ground (slope control). Power off,
confirm it with a multimeter first: about 10 kΩ from the chip's pin 8 (Rs) to GND, and 0 Ω from
pin 8 to one end of the resistor. Solder a thin wire to **that end of the resistor** (easier
than the chip's pin) and leave the resistor in place. If the 10 kΩ turns out to go somewhere
else, stop: the values here assume it pulls Rs to ground. The SN65HVD230 is in standby (driver
off, receiver on) with Rs above 0.75 × VCC, and in high-speed mode with Rs low.

**The power-up hold (a display on the car's bus).** A display's transmit pin is busy before its
firmware runs: the 2.1"'s boot ROM and bootloader print on GPIO43, and the 1.75"'s GPIO17
drops low for about 60 µs. Plugged straight into the car, a display therefore keeps its
transceiver's driver off while it boots: a **TPS3840PH29** supervisor
(push-pull, active-high, 2.9 V threshold) on the display's 3V3, with VDD and MR to 3V3,
**6.8 µF (±20 % or better) from CT to GND**, and its output to the module's Rs wire. Its
push-pull output overrides the module's 10 kΩ: high is standby, low is high-speed mode. TI gives
about 0.62 s per µF on CT, so it holds Rs high for about 4.2 s after 3V3 comes up (1.9 to 7.1 s
across the chip's and the capacitor's tolerances). That covers the 2.1"'s boot ROM and bootloader
text on GPIO43 and the 1.75"'s GPIO17 glitch, so a display plugged into the car puts nothing on
its bus at power-up. The receiver works in standby, so the readings appear during the hold.

- **`POWER_UP_HOLD_MS` follows the CT capacitor.** A display doesn't transmit until 8 s after it
  boots (`POWER_UP_HOLD_MS` in `gauge-core/src/link.rs`), which covers the longest hold with
  6.8 µF, about 7.1 s. A request sent during the hold would fail, and the failure would keep the
  mixture at `- -` until the gauge left the screen. **Don't fit 10 µF:** its hold can last 8.8 s,
  or 10.5 s with the capacitor 20 % high. For any other value, check the longest hold against
  `POWER_UP_HOLD_MS` with TI's equations (datasheet SNVSB03E, section 7.3.2).
- **Brown-out.** esp-hal 1.2 doesn't configure the ESP32-S3's brown-out detector, so it stays
  as the ESP-IDF second-stage bootloader that espflash flashes leaves it: its reset on (mode 1,
  which resets the system directly), at the chip's default threshold, **2.7 V** (ESP32-S3
  Technical Reference Manual v1.8, section 10.3.4.4; ESP-IDF's own apps lower it to about
  2.44 V, which esp-hal doesn't). The TPS3840's 2.9 V sits above that, so a dip deep enough to
  reset the S3 trips the hold too, and the reboot's ROM text stays off the bus. A very short dip
  is the exception: TI warns that if CT hasn't had time to discharge, the hold is shorter. A dip
  below 2.9 V that doesn't reset the S3 also starts a new hold: a request during it fails, and
  the mixture shows `- -` until the gauge leaves the screen and comes back.
- **Power-on and brown-out resets only.** A reset with the power held doesn't restart the
  hold: on the 2.1" the ROM text then goes out on D with Rs already low, and on the 1.75"
  GPIO17's 60 µs glitch may too (the datasheet lists it for power-up). The car build's
  watchdogs are off and a panic halts, so two sources remain: the EN button (don't press it
  with the display on the car's bus) and the S3's clock-glitch reset. That one is rare, but
  the ESP-IDF bootloader turns it on and esp-hal leaves it on; turning it off would be a
  firmware change.

**A display behind the hub needs no hold**, and no Rs wire: the module's 10 kΩ keeps its
transceiver in high-speed mode. The hub is the only thing on the car's bus, so the boot text
and the glitch reach only the display bus, where they cost little:

- **At key-on, nothing.** The hub and the displays power up together, and the hub's display
  side stays silent until the engine computer talks, then listens 1 s more
  (`hub::LISTEN_FIRST_MS`). The displays' boot text is done by then.
- **A display that restarts alone costs a moment.** If one display restarts while the rest run
  (a dip on its own supply, plugging it in live, its EN button, the S3's clock-glitch reset),
  its boot text or glitch collides with the hub's frames: the other displays miss a few frames,
  and the hub's display side may go bus-off and recover by itself. The 2.1"'s text lasts long
  enough that a mixture request another display has in flight may fail, and that display's
  mixture then shows `- -` until its gauge leaves the screen and comes back. The 1.75"'s
  glitch only forces a resend.
- **It still waits 8 s** (`POWER_UP_HOLD_MS`) before its first request, as it can't tell
  whether it has a hold, so the mixture shows `- -` for the first 8 s either way.
- **Never put it on the car's bus**, where its boot text or glitch would reach the car's
  modules at every key-on. Mark it as wired for the hub.

Each board's section has its wiring diagram: [the 2.1"](#waveshare-esp32-s3-touch-lcd-21),
[the 1.75"](#waveshare-esp32-s3-touch-amoled-175) and [the hub](#the-hub-esp32-c6-zero-b).

### Checks on the car

The checks that read a display's serial log need the 1.75", whose log is on USB: the 2.1"'s car
build logs nothing, and its `uart-log` build must never be on the car's bus. The hub's log is
on its own USB-C port.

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

**Checks on the car (headlights):**

1. **The serial log at startup** shows `CAN: receiving headlights (0x09a)`, and its 10 s line
   shows `headlights Some(false)` with them off.
2. **Low beams on.** The display dims about 1 s later and the 10 s line shows
   `headlights Some(true)`. Off again, it returns to the standard level about 1 s later.
3. **High beams, held on over the low ones:** it stays dimmed. **Parking lamps alone:** it
   doesn't dim. **A quick flash of the high beams** with the headlights off: no change.
4. **If it doesn't follow the lights,** log 0x09A with the adapter listen-only at the OBD-II port
   ([setup 4](#bench-testing)) and compare the high nibble of byte 0 in each position of the
   stalk with the table [above](#the-cars-frames) (`HEADLIGHT_BITS` in `gauge-core/src/can.rs`).
   If 0x09A never shows on a display behind the hub, the hub has older firmware, which doesn't
   forward it: the hub and the displays need flashing together.

**Checks on the car (hub):**

1. **Startup.** At key on the hub's log shows `hub starting`, then
   `hub: car heard; display port listening for 1000 ms` and, a second later,
   `hub: display bus up`. It must never show `hub: display port sees the car's frames; check
   the wiring`: that means the display port is on the car's bus (the miswired-port check;
   [setup 3](#bench-testing) tries it on the bench).
2. **The display finds the hub.** The 1.75"'s log shows `CAN: hub found (protocol 1)` and
   `CAN: receiving oil temp (hub) (0x602)`, and never `CAN: car frames seen`.
3. **Forwarding.** The tach, boost, coolant and intake air read as they do on a display plugged
   straight into the car (one wired with the [power-up hold](#transceivers)). In the hub's
   10 s line, `forwarded` and `sent` climb together and `dropped` stays at 0.
4. **Oil temperature** shows on every display and in the hub's 10 s line. After a cold soak it
   reads close to the outside air, like intake air.
5. **Polling follows the mixture gauge.** With the mixture gauge up, the display logs
   `CAN: requesting the mixture (normal mode)` (no earlier than 8 s after power-up), the hub
   `hub: polling the mixture`, and the gauge shows the AFR. Switch to another gauge: the
   display logs `CAN: listen-only`, the hub `hub: not polling (no request)`, and the 10 s
   line's `requests` count stops. Nothing is requested in demo mode.
6. **Backing off for a scan tool.** With a scan tool or a tuner's datalog reading live data at
   the OBD-II port while the mixture gauge is up, the hub logs `hub: not polling (Tester)` and
   the mixture shows `- -`. Polling resumes 10 s after the tool goes quiet.
7. **What reaches the car's bus.** With the adapter logging listen-only at the OBD-II port
   ([setup 4](#bench-testing)), the only frames from the hub are `7E0 02 01 34 00 00 00 00
   00`, about every 50 ms, starting and stopping with the mixture gauge.
8. **A display plugged straight into the car** (one wired with the
   [power-up hold](#transceivers)), with the mixture gauge up: its log shows
   `CAN: car frames seen (0x…); not transmitting` and never `CAN: hub found`, the oil
   temperature and the mixture show `- -`, and a scope on D never sees it go dominant after
   GPIO17's 60 µs low at power-up, which the hold keeps off the bus.

**Checks on the car (mixture):**

1. **Idle, warmed up.** Near 14.7, in white. In closed loop the marker may hop between
   neighboring segments.
2. **A lift.** Fuel cut reads about 29.4, gold, the marker on the last segment.
3. **A cold start.** What the engine computer reports before the A/F sensor's heater is ready
   is unknown; whatever it is gets shown. Note what it is.
4. **Tip-in.** The mixture reading trails boost by roughly 0.1–0.2 s (a little more with the
   hub in between), and at light boost the tune may not yet be rich, so the ring may flash red
   as boost passes 1 psi. If it does, raise `LEAN_BOOST_PSI` or add a delay before the warning
   comes on (`gauge-core/src/mixture.rs`).
5. **Power-up with the mixture gauge saved.** It shows `- -` for about 8 s, then the reading,
   with no gauge switch needed.

## Sensors

### Oil temperature

The conversion takes volts at the ADC input, so any ADC can feed it:

- **Oil temp**: a Steinhart–Hart curve. The thermistor sits on the high side of a divider
  with a **4.7 kΩ** fixed resistor to ground (`R_FIXED` in `gauge-core/src/sensor.rs`; set it
  to the resistor you use). With `x = V_out / V_3v3`, the thermistor's resistance in units of
  10 kΩ is `r = (R_FIXED / 10 kΩ) · (1 − x)/x`, and `1/T = A + B·ln r + C·(ln r)³`, where
  A = 2.945005e-3, B = 2.558579e-4 and C = −2.471206e-6. The curve was fitted to an 83-point
  calibration table for the sensor and matches every point to within 0.92 °C (`cargo test`
  checks this). A divider ratio below 0.005 (with 4.7 kΩ, colder than about 5 °F) means an
  open sensor and gives no reading; one above 0.99 means a shorted sensor and reads about 461 °F.
  - 4.7 kΩ rather than the old gauge's 10 kΩ keeps hot oil well under the ~3.1 V the
    ADC is good to: about 2.65 V at 285 °F (7.6 mV per °F there), 0.66 V at 120 °F and
    0.07 V at 32 °F.

The hub reads it (`firmware/hub/src/oil.rs`) and sends it to the displays in its engine frame;
the displays have no analog input of their own.

### Wiring the oil temperature probe

The probe is a two-wire oil temperature sender with a **50 kΩ NTC thermistor** inside
([the one used here](https://www.amazon.com/dp/B0D5GSK919)). The calibration curve agrees: it
gives about 52 kΩ at 25 °C (B25/85 ≈ 3990 K), falling to about 1.2 kΩ at 285 °F. It goes to the
hub, on the high side of a divider, with the 4.7 kΩ fixed resistor and a 100 nF capacitor at
the hub's end:

```
3V3 ──── probe ────┬──────────┬──── GPIO0 (ADC1)
                   │          │
                 4.7 kΩ     100 nF
                   │          │
GND ───────────────┴──────────┘
```

| On the hub | Connect to |
|---|---|
| 3V3 | one of the probe's wires |
| GPIO0 | the probe's other wire, the 4.7 kΩ resistor and the 100 nF capacitor |
| GND | the other ends of the 4.7 kΩ resistor and the 100 nF capacitor |

[The hub's diagram](#the-hub-esp32-c6-zero-b) shows this wiring with the rest of the hub's.

- **Orientation:** the probe is a thermistor, so either of its wires can go to 3V3.
- **Isolation:** neither wire may touch ground or the engine block, because one of them
  carries 3V3. This only works with a two-wire probe whose wires are isolated from its
  housing; a one-wire sender grounded through its threads doesn't fit this circuit.
- **Fixed resistor:** use 4.7 kΩ, not the old gauge's 10 kΩ. The firmware assumes it
  (`R_FIXED` in `gauge-core/src/sensor.rs`).
- **Expected voltages** at GPIO0: about 0.66 V at 120 °F, 2.65 V at 285 °F and 2.88 V at
  320 °F, the top of the gauge.
- **Bench test:** put a second 4.7 kΩ resistor where the probe goes. The oil gauge should read
  about 194 °F (185–205 °F is fine). With the input left open it shows `- -`.

## Building

### One-time setup

```sh
cargo install espup espflash --locked
espup install --targets esp32s3 --toolchain-version 1.97.0.0   # Xtensa Rust toolchain ("esp" channel)
```

- Run these outside `firmware/`. Its `rust-toolchain.toml` selects the `esp` toolchain, which
  doesn't exist until `espup install` has run.
- **Use toolchain 1.97, not the newest**, and don't run `espup update`, which installs the newest.
  From Rust 1.99 on, the compiler cuts the ESP32-S3 startup code of esp-hal 1.2 short: a
  display's firmware builds and flashes but never reaches `main`, and the watchdog restarts the
  board about every 8.5 s. If you have a newer toolchain, the `espup install` line above replaces
  it; `rustc +esp --version` shows which one you have. Updating to esp-hal 1.3 will lift this
  ([#1](https://github.com/poole-party/rusty-gauge/issues/1)).
- The hub (an ESP32-C6, RISC-V) builds with the same `esp` toolchain, which already has its
  target, `riscv32imac-unknown-none-elf`; nothing more to install.
- On Linux, espflash needs the libudev headers and pkg-config to build
  (`sudo apt install libudev-dev pkg-config` on Debian and Ubuntu).
- On Linux and macOS, run `. ~/export-esp.sh` in each new terminal before building the
  firmware, so the Xtensa linker is on `PATH`, or add that line to your shell's startup file.
  On Windows, open a new terminal after installing, or run `~/export-esp.ps1`.

### Host: tests, simulator and bench scripts

```sh
cargo test -p gauge-core          # sensor math, CAN decoding, the link's rules, scales, zones, menu, renderer, ...
cargo run -p sim                  # writes sim/out/480x480/*.png, a contact sheet and screens.png (the README's, for docs/)
cargo run -p sim -- sweep         # also writes one frame per second of a 30 s demo sweep
GAUGE_PANEL_SIZE=466x466 cargo test -p gauge-core   # tests at another panel size
GAUGE_PANEL_SIZE=466x466 cargo run -p sim          # screens at another panel size
python3 -m unittest discover -s tools/bench        # the bench scripts' frame layouts (no python-can needed)
```

### Firmware

Build a display from its board's folder: its `.cargo/config.toml` sets the target, the flash
settings and the panel size. Plug the board in by USB-C, then:

```sh
. ~/export-esp.sh                            # Linux and macOS, once per terminal
cd firmware/boards/amoled-1-75               # or firmware/boards/lcd-2-1
cargo run --release                          # build, flash and open the serial monitor
cargo run --release --features test-pattern  # color bars and alignment marks, for bring-up
cargo run --release --features boot-demo     # start with demo mode on
cargo run --release --features scroll-bench  # scroll the menu by itself, to time scroll frames
```

On the 2.1", `scroll-bench` turns on `uart-log`, and a `uart-log` build is for the bench only:
its log goes out on the transceiver's D whenever the board runs on J9 power, until the first CAN
frame it receives takes the pin off UART0, so **never install it in the car** (see
[its section](#waveshare-esp32-s3-touch-lcd-21)). Reflash a default build before it goes back
in.

Both boards flash with **QIO at 80 MHz**; the `cargo run` runner does this. On the 2.1",
espflash's default, DIO at 40 MHz, makes the picture jump while the gauge animates (see its
design notes). If you call espflash yourself, pass `--flash-mode qio --flash-freq 80mhz`.

**The hub** builds the same way, from its own folder, whose `.cargo/config.toml` sets its
target (`riscv32imac-unknown-none-elf`) and its runner. It has no features. Plug it in by
USB-C, then:

```sh
. ~/export-esp.sh                            # Linux and macOS, once per terminal
cd firmware/hub
cargo build --release                        # compile check, no board needed
cargo run --release                          # build, flash and open the serial monitor
```

Every 10 s a display's serial log (the 1.75"'s, or a `uart-log` 2.1"'s) reports the readings,
render timing, full redraws and the panel's own numbers: late frames on the 2.1"; on the 1.75",
windows sent, the slowest update (every window of one frame, from the TE edge on), the longest
wait for TE, and TE misses. It ends with the slowest whole pass of the frame loop (drawing and
presenting a frame) and how much of it was drawing, and the number of frames, and warns when a
pass runs over the 30 fps budget. On the 1.75", a pass that moves the picture for burn-in
protection (logged as `pixel shift`, every 90 s) sends the whole screen. In demo mode it also
logs each turn of the sweep, about 15 000 ms apart. The hub's 10 s line is described in
[its section](#the-hub-esp32-c6-zero-b). Ctrl+C closes the monitor.

**Editor:** open a board's folder (for example `firmware/boards/amoled-1-75`), or
`firmware/hub`, rather than `firmware/`, so rust-analyzer reads that folder's
`.cargo/config.toml` and builds gauge-core at its panel size and for its target. Opened at
`firmware/`, gauge-core builds at 480×480 and the 1.75"'s size check shows as an error.

## Bench testing

**The adapter** is a Jhoinrch **RH-02** USB-CAN adapter (CANable 1.0 design, candleLight
firmware). Linux's `gs_usb` driver makes it a SocketCAN interface, `can0`. Its bitrate and
listen-only mode are `ip link` settings, not the scripts':

```sh
sudo ip link set can0 down
sudo ip link set can0 type can bitrate 500000 listen-only off one-shot on berr-reporting on   # setups 1–3: the scripts send
sudo ip link set can0 type can bitrate 500000 listen-only on one-shot off   # setup 4: the car
sudo ip link set can0 up
candump -t d -e can0,0:0,#FFFFFFFF                       # log every frame and error frame
```

**`one-shot on` for setups 1–3:** on the bench nothing acknowledges the adapter's frames at
first, because the displays and the hub's car side start listen-only, which never sends an
acknowledgment. Without one-shot the adapter's firmware resends its first unacknowledged frame
forever, the frames behind it never go, and within a second the script stops with a
transmit-buffer error from python-can. Sent once each, the frames reach the listening nodes
once the adapter has gone error passive, after its first 16. (The hub's display side doesn't
have this problem: it sends in self-test mode.)

**`#FFFFFFFF` in the `candump` command** asks for error frames: `-e` only makes them readable,
and without the mask none arrive, however many errors there are. (`0:0` keeps every data frame.)
The checks below that say `candump -e` mean this whole command.

**`berr-reporting on`** makes the adapter report every bus error it sees, as an error frame in
`candump -e`. Without it, current candleLight reports only its own state changes (error
warning, error passive, bus-off), so a display's stray bit would never show.

**The adapter's firmware.** `one-shot` needs candleLight from June 2024 or later, and
`berr-reporting` from June 2026 or later. On older firmware `ip link` refuses the setting with
`RTNETLINK answers: Operation not supported`. Firmware from between those dates reports every
bus error anyway, so there leave out `berr-reporting on`. Older than that, update the adapter
over USB DFU: candleLight's CI builds include the CANable image (`canable_fw`), and its README
gives the `dfu-util` steps.

The adapter has a built-in 120 Ω terminator; check on the board how it is switched in. A
multimeter is enough for the Rs levels; no logic analyzer is needed.

**The scripts** in `tools/bench/` need Python 3 and python-can (`pip install python-can`):

- `hub.py` plays the hub for a display on its own: heartbeats every 100 ms, and the engine frame
  every 50 ms with an oil temperature of 212 °F and, while a request arrived in the last 300 ms,
  an AFR of 14.7. It prints the requests it hears and flags anything else. `--bad-magic` sends
  heartbeats with the wrong magic; `--version N` another protocol version; `--gap-ms N` stops
  all sending for N ms every 10 s (over 1000 loses the hub); `--car-id` sends one foreign car
  frame (0x200) after 5 s, which latches the display's car lock.
- `car.py` plays the car for the hub's car port: the five gauge frames at about the car's rates
  (0x202 every 10 ms, 0x0FD every 20 ms, 0x166 every 50 ms, 0x420 and 0x4FA every 100 ms) with
  values sweeping over 30 s, the lights frame (0x09A every 100 ms) with the headlights on for the
  second half of each sweep, and an answer to each mixture request on 0x7E0 with OBDb's replies
  in turn. It prints every frame it receives and flags anything but a mixture request to 0x7E0.
  `--engine-silent` sends no frames and no replies; `--no-mixture` never answers PID 0x34;
  `--scan-tool` adds a non-mixture 0x7E8 reply every 2 s, for the hub's 10 s back-off.
- Both **listen for 1 s before sending anything and refuse to start** (`REFUSING TO START`) if
  they hear any frame, so neither starts on **an awake** car's bus if plugged in by mistake. A
  sleeping car (key off) is as silent as the bench, so this can't catch it: **keep the adapter
  `listen-only on` whenever it is on the OBD-II port** (setup 4). On the bench nothing else
  talks first: the hub's car side and the displays stay silent until they hear something.
  Ctrl+C stops them.
- `frames.py` has the layouts. It **repeats the link's byte tables** (and the mixture's request
  and replies) on purpose, rather than calling gauge-core, so a mistake made the same way in
  gauge-core's encoder and decoder still shows up. The cost is that a protocol change touches
  `gauge-core/src/link.rs` and `tools/bench/frames.py` together.
  `python3 -m unittest discover -s tools/bench` tests the layouts, without python-can.

```sh
python3 tools/bench/hub.py --channel can0        # setup 1
python3 tools/bench/car.py --channel can0        # setups 2 and 3
```

**Setups** (all at 500 kbit/s):

| Setup | Adapter's 120 Ω | What it checks |
|---|---|---|
| 1. A display alone, the adapter as the hub (`hub.py`) | on | The heartbeat gate (found, lost, wrong magic or version); oil temperature and AFR shown; requests every 100 ms only while the mixture gauge is on screen (none in demo mode); the car lock; with D unwired, the transmit-failure log; readings appear during the power-up hold |
| 2. Hub and displays, the adapter as the car on the hub's car port (`car.py`); the display bus terminated at both ends | on (the hub's car-side module has none) | The hub's listen-first start; forwarded gauges; the displays dimming and coming back every 15 s with `car.py`'s headlights; oil temperature (the probe, or a 4.7 kΩ resistor in its place); polling only while the mixture gauge is on screen, with Rs low only then (multimeter); the hub's self-test mode still acknowledging display requests; the back-off with `--scan-tool`; no polling with `--engine-silent`; nothing from the hub but mixture requests |
| 3. The miswired hub: its car and display ports and the adapter (`car.py`) joined on one bus | on (with the display-side module's, 60 Ω) | The hub refuses to transmit on its display port and logs the wiring warning |
| 4. The car: the adapter at the OBD-II port, listen-only, logging with can-utils' `candump` | off (the car's bus is terminated) | The car's own frames and replies; later, the hub's requests in the car starting and stopping with the mixture gauge |

**Bench checks for a display** (setup 1, the 1.75"'s log):

- **The power-up hold** (a display wired with one). Measure Rs at power-up: it must fall
  after the 2.1"'s boot text on D has ended, and before 8 s. Then power up with the mixture gauge as the saved gauge: the first request must
  succeed, with no gauge switch.
- **Requests stop cleanly.** After the mixture gauge leaves the screen, `candump -e` (with
  `berr-reporting on`) shows no more requests. With nothing acknowledging `hub.py` any more,
  the adapter's own errors follow and are expected: `no-acknowledgement-on-tx` on its frames,
  and `controller-problem` frames as it goes error warning, then error passive. Any other
  error frame (a bit, stuff or form error) points at the display. A scope on D, triggered on a
  falling edge while the gauge comes up and goes away, must show no dominant pulse as the
  display enters or leaves normal mode.
- **After more than a few seconds of requests** the adapter is error active again, so when the
  gauge leaves the screen it loses about 16 frames (about 0.5 s of `hub.py`'s 30 a second)
  before it is error passive. The display may then log `CAN: no valid oil temp (hub) (0x602)
  for 500 ms` and show the oil temperature as `- -` for a moment. That is the adapter, not the
  display.
- **A default 2.1" build:** GPIO43 is silent after the ROM text.
- **D unwired:** exactly one `CAN: transmit failed; is the transceiver's D wired to …?`, then
  `CAN: listen-only`, and the mixture stays at `- -` until the gauge leaves and comes back.
- **The hub going away mid-request** (as when it reboots): with requests going out, take the
  adapter down (`sudo ip link set can0 down`; `hub.py` stops with an error) for a few seconds,
  then bring it up and restart `hub.py`. Expect one `CAN: transmit failed …` line, `CAN: hub
  lost`, then `CAN: hub found (protocol 1)` and the requests again, with no gauge switch.
- **The car lock:** `hub.py --car-id` gives `CAN: car frames seen (0x200); not transmitting`
  and no more requests. For an extended frame, send a 29-bit ID whose top 11 bits fall in a
  filter group, such as `cansend can0 08080000#00` (top 11 bits 0x202): expect the
  `(0x08080000, extended)` line and no more requests.

**Bench checks for the hub** (setup 2 unless noted, the hub's log):

- **Rs** stays above 2.5 V from power-up, through boot and while idle, and goes low only while
  polling. D stays recessive across the car side's mode switches.
- **GPIO16** stays high from the end of the ROM text until `hub: display bus up`, and stays
  quiet through a reset and a panic, apart from the boot ROM's text.
- **Polling.** The self-test controller acknowledges the displays' requests, so the hub reaches
  `hub: polling the mixture`, and its first request is acknowledged (no failure line).
  `car.py` flags nothing.
- **No acknowledgment.** While the hub polls, take the adapter off the bus
  (`sudo ip link set can0 down`; `car.py` stops with an error). The RPM is still live for
  500 ms, so the hub sends its next request and nothing acknowledges it: expect one `hub:
  mixture request failed (…)` line, then `hub: not polling (TransmitFailed)` and Rs high (then
  `EngineQuiet` once the RPM goes stale). Bring the adapter back up and restart `car.py`: still
  no requests until the gauge leaves the screen and comes back.
- **A forced panic while polling** (a test build): Rs reads above 2.5 V afterwards, and
  `candump -e` shows the hub no longer acknowledging `car.py`'s frames. Within about 1 s the
  watchdog restarts it (`hub: restarted by the watchdog`).
- **A forced hang while polling** (a test build: a loop that never yields, in the display or
  oil task): within about 1 s `candump -e` shows the hub no longer acknowledging `car.py`'s
  frames, Rs reads above 2.5 V, and the log shows `hub: restarted by the watchdog`.
- **Forwarding never refuses the port.** Watch the 10 s line for minutes: the display port
  stays `Transmitting`, since the hub never hears its own forwarded 0x202.
- **Display side D unwired:** one `hub: display bus send failed (…)` line, no flood of them, and
  the 10 s line keeps printing.
- **Rates under load** (in the car, with the adapter listen-only on the display bus and its
  120 Ω off): 0x600 arrives at about 10 Hz and 0x602 at about 20 Hz among the forwarded frames.
- **The oil reading** recovers after an ADC timeout (`oil: ADC answering again`).
- **Setup 3:** the refusal line appears once, and `car.py` sees no 0x600 or 0x602 from the hub.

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
  - Changed segments are redrawn in arcs of up to three, each its own rectangle. Neighboring
    segments' boxes overlap, so one box over them all would take in the middle of the dial
    whenever many change at once.
  - The mixture's lean warning turns 29 segments red at once. Cutting and painting them took
    about 17 ms on the 1.75", so with the push and the wait for the panel's sync the frame
    ran past 33 ms. So the face is also kept, in a second PSRAM buffer, with the whole ring
    already red: switching the warning copies the ring's arcs from it and redraws only the
    marker's segment, in about 7 ms.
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
- **Brightness and auto dim pages**: one slider, drawn over the same snapshot as the menu's other
  pages. A step redraws only the slider between its old and new ends, the level, and whichever of
  the warning, `−` and `+` changed. The level it shows is only on trial until `SAVE`:
  `App::panel_pct` picks it while a page is open, otherwise the saved dimmed or standard level
  as the headlights call for, and the frame loop sends the panel whatever that gives whenever it
  changes. The menu's percentages run from the board's `min_panel_pct` (0%) to all the panel can
  do (100%), so below 100% the panel runs a little above the menu's figure: with a minimum of
  5%, at 62% when the menu says 60%.

## Adding a board

1. Copy a board folder under `firmware/boards/` whose panel and chips are closest, and rename
   its package.
2. In its `.cargo/config.toml`, set `GAUGE_PANEL_SIZE` (and the flash settings if they
   differ). Update the size check in its `main.rs`.
3. In `main.rs`, set the pins and the power-up order: PSRAM, settings, buses, panel, first
   frame, brightness, then the touch and CAN tasks and the shared frame loop
   (`gauge_firmware::gauge_loop::run`, given the settings as loaded, and what the display needs
   from the brightness: its default standard and dimmed levels, the panel's level at 0%, and
   whether it can burn in). The CAN task takes
   `can::CanPins`: the receive pin, the transmit pin and its name for the log. Wire them as
   under [Transceivers](#transceivers), with the pull-up on D and, for the car's bus, the
   power-up hold on Rs, so no boot text or pin glitch reaches the car's bus. A build whose
   transmit pin carries its log (the 2.1"'s `uart-log`) passes none, and passes that pin as
   `log_tx` instead, which the CAN task takes off UART0 at the first frame it receives; every
   other build passes `log_tx: None`.
4. Reuse the drivers in `firmware/common/`, or add one there for a new chip: a display
   implements `Panel`, a touch controller `TouchController`.
5. Embassy tasks can't be generic, so the board declares small `#[task]` wrappers that call
   the shared loops (`touch::run`) with its own types. See the existing boards.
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
