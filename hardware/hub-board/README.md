# Hub board

One board that replaces the hub's hand wiring: the ESP32-C6-Zero-B, both CAN transceivers, the
oil temperature divider, and a 12 V to 5 V converter that powers the displays. Three connectors
run out to the displays, each with 5 V, CAN-H, CAN-L and GND. Every part is surface mount, on the
top side; the module is soldered down by its castellations.

**Rev A hasn't been built or tested.** The files pass the checks listed at the
[end](#what-was-checked), but no board has been made from them yet.

![The hub board at an angle](docs/board-angle.png)

| Top | Bottom |
|---|---|
| ![Top of the board](docs/board-top.png) | ![Bottom of the board](docs/board-bottom.png) |
| ![Top copper and labels](docs/copper-top.png) | ![Bottom copper and labels](docs/copper-bottom.png) |

70 × 52 mm, 2 layers, 1.6 mm, four M3 holes 3.5 mm in from the edges. The notch in the top edge is
for the legs of the module's USB-C connector, which come through its underside.

## Files

| File | What |
|---|---|
| `fab/hub-board-gerbers.zip` | Gerbers and drill files: upload this to either fab |
| `fab/jlcpcb-bom.csv`, `fab/jlcpcb-cpl.csv` | JLCPCB assembly: parts list and placement |
| [`bom.csv`](bom.csv) | Every part on the board, with quantities, part numbers and LCSC codes |
| [`harness.csv`](harness.csv) | The mating plugs, crimps and fuse for the cables |
| [`docs/schematic.pdf`](docs/schematic.pdf) | Schematic |
| [`docs/fit-check-and-assembly.pdf`](docs/fit-check-and-assembly.pdf) | Page 1: the board at 1:1, to try parts on. Page 2: where every part goes |
| `hub-board.kicad_pro` and the rest | The KiCad 10 project |

## Before ordering

1. **Check the module against the paper.** Print page 1 of the fit check at 100 %, measure its
   50 mm bar, and lay the module and the connectors on it. The footprint follows Waveshare's
   drawing (18 × 25 mm, 9 castellations a side, 2.54 mm apart), and the KLAYERS module is a clone.
   Look at its underside too: nothing but the USB-C legs should stick out.
2. **Check the module's pins by continuity**, as in the main README: HV_VCC, GND, 3V3 and
   GPIO0, 3, 16, 17, 21 and 22.
3. **Measure what a display draws** at 5 V and full brightness. Each port is good for 1 A
   (the connector's rating), less in a hot car: its resettable fuse holds 1.1 A at room
   temperature and roughly 0.7 A near 70 °C. The converter gives 3 A in all, hub included.

## Ordering

**JLCPCB, assembled.** Upload the zip: 2 layers, 1.6 mm, 1 oz copper, any finish. "Castellated
holes" stays *No* (they are on the module, not this board). Turn on PCB assembly, top side, and
give it the two `jlcpcb-*.csv` files. In the placement preview, check pin 1 of U2, U3 and U4, the
stripes on D1 and D3, D4 and D5's single pin, and that the plugs go into J1–J5 from outside the
board. JLCPCB's zero angles differ from KiCad's. U3, U4, D4, D5 and J3–J5 are already corrected
from a published table; U2 isn't in it and is corrected like U3, and J1 and J2 aren't either and
are left as KiCad has them, so look hardest at those three. U1 isn't in the files: you solder it
yourself.

**OSH Park, bare boards.** Upload the zip, not the `.kicad_pcb`: their importer was on KiCad 9 when
this was written, and this is a KiCad 10 file. Their price was $5 per square inch for three
copies, so about $28. Order the parts from `bom.csv`, and a stencil made from `F_Paste.gtp` in the
zip. U2 has a pad under it, so it needs hot air or a hot plate, not just an iron.

## Bill of materials

40 parts per board, 39 of them placed by the assembler. The full list with makers and notes is in
[`bom.csv`](bom.csv). LCSC codes were checked on 2026-12-31; at that day's unit prices the 39 come
to about $7.30, before minimum quantities, assembly and shipping.

| Qty | Refs | Part | LCSC |
|---|---|---|---|
| 1 | U1 | ESP32-C6-Zero-B module (the one you have) | – |
| 1 | U2 | TI LMR16030SDDAR, 60 V 3 A buck converter | C136648 |
| 2 | U3 U4 | TI SN65HVD230DR, CAN transceiver | C12084 |
| 2 | D1 D3 | MDD SS510B, 100 V 5 A Schottky, SMB | C65011 |
| 1 | D2 | Littelfuse SMBJ33CA, TVS, SMB | C83325 |
| 2 | D4 D5 | onsemi NUP2105LT1G, CAN protection, SOT-23 | C14486 |
| 1 | L1 | APV APH0630T100M, 10 µH | C5349698 |
| 2 | C1 C2 | Murata GRM32ER72A225KA35L, 2.2 µF 100 V, 1210 | C86054 |
| 3 | C6 C7 C8 | Samsung CL32B226KAJNNNE, 22 µF 25 V, 1210 | C309062 |
| 6 | C3 C4 C5 C9 C10 C11 | YAGEO CC0603KRX7R0BB104, 100 nF 100 V, 0603 | C113803 |
| 1 | R1 | 100 kΩ 1 %, 0603 | C25803 |
| 1 | R2 | 16.9 kΩ 1 %, 0603 | C25954 |
| 1 | R3 | 49.9 kΩ 1 %, 0603 | C23184 |
| 2 | R4 R10 | 1 kΩ 1 %, 0603 | C21190 |
| 2 | R5 R9 | 4.7 kΩ 1 %, 0603 | C23162 |
| 1 | R6 | 10 kΩ 1 %, 0603 | C25804 |
| 2 | R7 R8 | 120 Ω 1 %, 1206 | C114928 |
| 3 | F1 F2 F3 | BHFUSE BSMD1206-110-16V, resettable, 1.1 A hold | C2803346 |
| 1 | F4 | TECHFUSE nSMD020-30V, resettable, 0.2 A hold | C69680 |
| 1 | J1 | Molex 43045-0409, Micro-Fit 2×2 | C587569 |
| 1 | J2 | Molex 43650-0212, Micro-Fit 1×2 | C240839 |
| 3 | J3 J4 J5 | JST SM04B-GHS-TB(LF)(SN), GH 4-pin | C189895 |

For the cables, per board: one Molex 43025-0400 and one 43645-0200 housing with six 43030-0001
crimps, three JST GHR-04V-S housings with twelve SSHL-002T-P0.2 crimps, and a 3 A inline fuse and
its holder.

## Connectors

| Pin | J1 CAR (Micro-Fit 2×2) | J3–J5 DISPLAY (JST GH) |
|---|---|---|
| 1 | +12 V, **switched**, through a **3 A inline fuse** at the tap | +5 V |
| 2 | CAN-H (OBD-II pin 6) | CAN-H |
| 3 | GND | CAN-L |
| 4 | CAN-L (OBD-II pin 14) | GND |

**J2 OIL TEMP** takes the probe's two wires, either way round. The car and display connectors are
different families, so they can't be swapped.

**At each display**, the port's CAN-H, CAN-L and GND go to the display's own SN65HVD230 module,
wired as "behind the hub" in the [main README](../../README.md#transceivers): 120 Ω removed, and
4.7 kΩ from D to 3V3. +5 V goes to J9 pin 2 on the 2.1", and to the 5 V input on the 1.75". Don't
connect a second 5 V supply to the same display. Use 26 AWG in the GH plugs, with CAN-H and CAN-L
twisted together.

**JP1, the display bus's termination.** The bus needs 120 Ω at each of its two ends.

- *Cables straight from the ports, one per display:* leave JP1 as made (closed). Both 120 Ω are
  then on the board. Keep each cable short, about 1 m or less (a rule of thumb, not measured).
- *One long cable from display to display:* cut JP1's bridge, and put 120 Ω across CAN-H and CAN-L
  at the far end, as in the main README.

## Building one

1. Fit everything but U1, or have it assembled.
2. **Before soldering the module**, feed J1 pins 1 and 3 from a 12 V supply limited to about
   0.2 A. The 5V pad should read about 5.2 V, and so should pin 1 of J3, J4 and J5. If not, stop.
3. Power off. Solder U1 with its USB-C over the notch: tack two opposite corners, check it is
   square and flat, then do the rest.
4. Power up again: the 3V3 pad should read 3.3 V. Flash over USB-C (`firmware/hub`). USB powers the
   hub but not the displays.
5. **Before connecting the car's bus**, check that U3 pin 8 (Rs) reads about 3.3 V with the hub
   idle, which is standby: driver off. With the power off, J1 pins 2 to 4 must not read 120 Ω.
6. Bench test as in the [main README](../../README.md#bench-testing), then install.

No firmware change is needed: the pins are the ones `firmware/hub` already uses.

## What differs from the hand-wired hub

- **5 V, not 12 V, into HV_VCC**, which the main README allows. The converter is rated for 60 V in
  (65 V maximum), and D2 clamps at about 53 V, so there is more margin in a load dump than the
  module's own 40 V regulator has.
- **3 A inline fuse, not 1 A**, since the displays run through it too.
- **No 10 kΩ from the car side's Rs to ground.** The breakout modules have one; here R4 (1 kΩ to
  3V3) is alone, so Rs idles at 3.3 V instead of 3.0 V, further into standby. GPIO3 still pulls it
  low to poll.
- **No 120 Ω on the car's side**, and no place for one: the car's bus is already terminated.
- **On the probe**, F4 limits the current from 3V3 if a wire chafes through to ground, and R10
  (1 kΩ) is in series with GPIO0. Neither protects the hub from a probe wire shorted to 12 V, so
  route it with care. R9 is `R_FIXED` in `gauge-core/src/sensor.rs`.

The module's GPIO1, 2, 4, 5, 14, 15, 18, 19 and 20 aren't connected, but each castellation's pad is
labeled and long enough to solder a wire to (oil pressure and the tire radio are reserved there).

## Changing it

Open `hub-board.kicad_pro` in KiCad 10. After a change, run ERC and DRC, then from this folder:

```sh
kicad-cli pcb export gerbers --layers F.Cu,B.Cu,F.Paste,F.Mask,B.Mask,F.SilkS,B.SilkS,Edge.Cuts \
    --subtract-soldermask --use-drill-file-origin -o gerbers/ hub-board.kicad_pcb
kicad-cli pcb export drill --format excellon --drill-origin plot --excellon-units mm \
    --excellon-separate-th -o gerbers/ hub-board.kicad_pcb
kicad-cli pcb export pos --format csv --units mm --use-drill-file-origin --side front \
    -o positions.csv hub-board.kicad_pcb
```

Zip the contents of `gerbers/`. `fab/jlcpcb-cpl.csv` is `positions.csv` with JLCPCB's column names
and these added to the rotation: 270° for U2, U3 and U4, and 180° for D4, D5 and J3–J5.

## What was checked

- KiCad's electrical and design rule checks: no violations, nothing unconnected, and the board
  matches the schematic. The rules are within both fabs' limits.
- The wiring, against a list written separately from the main README, the hub's firmware and the
  datasheets: all 27 nets match.
- The Gerber zip itself, read back without KiCad: every pad connects to exactly the pads it should,
  with no opens or shorts, and the outline and holes are the right size.
- The parts list and the placement file name the same 39 parts, each at its place on the board.

Not checked: anything on real hardware, including the converter under load, heat, radio range and
the fit of the module and connectors.
