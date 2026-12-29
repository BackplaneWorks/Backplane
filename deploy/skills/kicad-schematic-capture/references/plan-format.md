# plan.json: fields and worked patterns

Everything is in **whole units of 1.27 mm (50 mil)**; x grows right, y grows **down**. `kicad_edit` `{pins: "Lib:Symbol"}` answers pin offsets in the same units, so a pin sits at `part.at + offset`.

The plan is given inline as `{plan_check: {plan: {...}}}` / `{plan_apply: {plan: {...}}}`, or as the absolute path of a `.json` file (`{plan: "/abs/plan.json"}`); the schematic is the call's `path`. A key the format does not have (in the op, the plan, a block, a part or an entry) is refused by name, never ignored.

## Top level

| key | meaning |
| --- | --- |
| `paper` | `auto` (A4 if everything fits, otherwise A3), or a name: `A4` (234 x 165 units), `A3` (330 x 233), `A2` (467 x 330) |
| `title`, `rev`, `company`, `date`, `comments` | title block (`date` defaults to today; `comments` is a list of up to 9 lines) |
| `blocks` | the functional blocks, each with its own content (below) |
| `rows` | optional: which blocks share a row, top to bottom; a nested list stacks blocks in one column; `"notes"` and `"legend"` may be named too (inside a stack, or as a row). Without it `plan_check` arranges the blocks itself, in their listed order |
| `netclasses` | `[{"name", "color", "nets": ["+3V3", "I2C_*"]}]`: wire colours, and the legend |
| `notes` | list of sentences, placed under a DESIGN NOTES heading |
| `legend` | `false` to leave the colour legend out |

## blocks

```json
{"title": "MCU", "color": "blue",
 "parts": [...], "wires": [...], "power": [...], "labels": [...], "nc": [...], "flags": [...]}
```

- A block's coordinates are its own: any origin, negative numbers allowed. Put the main part at `[0, 0]` and place the rest relative to it.
- The box is computed: content plus 4 units of margin (7 on top for the title). Blocks of one row get the same height; rows are widened a little so their right edges line up. You never give a box. A block above the title block (bottom right, 89 x 30 units) ends above it.
- A point is `"REF.PIN"` (pin number, as answered by `{pins}`) or `[x, y]`. References are those of the block's own parts: plan blocks connect through matching local labels and power symbols.
- Findings from `plan_check` give positions in the block's own coordinates: `@ [12, -6] in "MCU"`.
- `{plan_check: {plan, layout: true}}` answers the rows used and each block's size. A row that is much taller than its neighbours, or a block much wider than its content needs, is a sign to move blocks between rows: copy the answered `rows`, rearrange, check again.

(Older plans with top-level `parts`/`wires`/... in sheet coordinates and blocks given as `{"title", "box": [x0, y0, x1, y1]}` still work; do not mix the two forms.)

## parts

```json
{"ref": "U1", "lib": "MCU_Microchip_ATtiny:ATtiny1616-M", "value": "ATtiny1616", "at": [84, 70],
 "rot": 0, "unit": 1, "fp": "Package_DFN_QFN:VQFN-20-1EP_3x3mm_P0.4mm_EP1.7x1.7mm",
 "mpn": "ATTINY1616-MNR", "fields": {"Manufacturer": "Microchip"}, "text": "above"}
```

- `at` is the symbol origin (for most symbols the body centre). Use even numbers.
- `rot` turns the symbol counter-clockwise: 0, 90, 180, 270. Ask `{pins: {symbols: "Lib:Symbol", rot: 90}}` to see where the pins end up.
- `mirror`: `"y"` swaps left and right, `"x"` top and bottom (KiCad's own transform: `rot` first, then the mirror in sheet space). Ask `{pins: {symbols: "Lib:Symbol", rot, mirror: "y"}}` for the pins; a mirrored IC gets its reference and value placed (`text`) like a rotated one.
- `unit`: for multi-unit symbols (dual op-amps, gate packs) write one entry per unit with the same `ref` and `lib`; `value`/`fp`/`mpn` on one of them is enough. The power unit is a unit too (`{pins}` lists every unit with its pins): place it beside its decoupling capacitor and wire it like any other part.
- `text`: where the reference and value go: `right`, `left`, `above`, `below`, `split` (reference above, value below). Default: vertical two-pin parts `right`, horizontal ones `split`, ICs keep the library placement (rotated ICs `above`).
- `fp` and `mpn` are expected on every part; `plan_check` reports the ones missing.

Two-pin parts (`Device:R_Small_US`, `C_Small`, `L_Small`, `LED_Small`, `D_Small`, `FerriteBead_Small`...) have pins 2 units either side of the origin: at rot 0 pin 1 is at `[x, y-2]` and pin 2 at `[x, y+2]`; at rot 90 pin 1 is at `[x-2, y]`, pin 2 at `[x+2, y]`; rot 180 and 270 swap them. Always confirm with `{pins}`, especially for diodes and LEDs (which end is the cathode).

## wires

```json
"wires": [
  ["C1.1", "C2.1"],                      // straight: both pins at the same y
  ["C2.1", [84, 42], "U1.4"],            // via a corner point
  ["U1.14", "R2.1"],                     // not in line: a square corner is added
  [[40, 77], [62, 77], "U1.16"]          // start from a point on another wire: junction is added
]
```

(Comments are for this page only; JSON has none.)

- A wire that ends on the middle of another wire, or three wire ends at one point, get a junction dot automatically. Two wires that merely cross do **not** connect.
- A wire must end **at** a pin tip, never pass over one: if a part's pin lies on the path, end the wire there and start the next one from the pin.
- Draw each stretch once. Collinear overlapping wires are reported.
- A wire may not pass through a symbol body or over text; route around or move the part.

## power

```json
"power": [
  {"pin": "C1.2", "net": "GND"},             // symbol hangs from the pin (bottom pins for ground)
  {"pin": "C1.1", "net": "+3V3"},            // symbol stands on the pin (top pins for rails)
  {"pin": "U3.2", "net": "GND", "stub": 3},  // a side pin: L-shaped stub, then down
  {"at": [40, 38], "net": "VBUS"}            // on a wire point
]
```

Short form when nothing else is needed: `"power": {"C1.2": "GND", "C1.1": "+3V3"}`.

- Ground-like nets (`GND`, `GNDA`, `VSS`, `-5V`...) always point down, everything else up.
- The symbol used is `power:<net>` when the library has it; any other name is drawn with a generic rail symbol carrying that name, and that name is the net name.
- On a side pin the symbol sits at the end of an L: `stub` units out from the pin (default 2), then `drop` units up or down (default 2). Change them when two symbols would collide or the L would land on a neighbouring wire.
- Leave 4 units free above a rail symbol and below a ground symbol for the symbol and its text.

## labels

```json
"labels": [
  {"pin": "U1.1", "net": "UART_TX"},                       // on a pin: stub outward, text beyond
  {"pin": "U1.2", "net": "UART_RX", "stub": 4},
  {"at": [112, 58], "net": "I2C_SDA", "dir": "right"}      // on a wire end
]
```

Short form: `"labels": {"U1.1": "UART_TX", "U1.2": "UART_RX"}`.

- A label's text runs away from the part for `0.9 x characters` units. `plan_check` reports text that hits anything.
- **Never use global labels (`global_label`) on any sheet.** Plans reject `"global": true`. Use direct wires for nearby connections, including passives, pull-ups, pull-downs and decoupling. Plan labels are conventional local net labels (`label`). Matching names on the same sheet connect even in different blocks.
- Use each signal name at both ends unless it only documents a directly wired net.
- Use `power` entries for rails such as GND, +3V3, +5V, VDD and VBUS. Never use local or global text labels for rails.
- Group related signals (SPI, I2C, UART, GPIO banks, data, address and multi-channel groups) into buses with `bus_entry` breakouts and local labels on member wires. Between sheets, wire the parent `sheet` pins and use matching `hierarchical_label` items in the child, including hierarchical buses for groups.
- Buses and sheet interfaces are separate KiCad edits outside the plan format. Restore them after a redraw and check the full hierarchy with `audit` and `nets`.

## flags

`plan_check` reports `needs_pwr_flag` for each net that needs one and `flag_not_needed` for each that does not. Put a flag on a **free stretch of wire** on that net (not on a pin that already carries a power symbol), with 4 units of free space above it. If you draw a short tail for the flag, the flag goes on the tail's end.

## Worked patterns

All of these come from plans that pass `plan_check`, `audit` and ERC. Coordinates are examples in one block's own units; keep the relative geometry.

### Decoupling bank beside an IC supply pin

IC `U1` at `[84, 70]`, its VCC pin 4 on top at `[84, 54]`, GND pin 3 at the bottom.

```json
"parts": [
  {"ref": "C1", "lib": "Device:C_Small", "value": "100nF", "at": [48, 44], "fp": "...", "mpn": "..."},
  {"ref": "C2", "lib": "Device:C_Small", "value": "1uF",   "at": [56, 44], "fp": "...", "mpn": "..."}
],
"wires": [
  ["C1.1", "C2.1"],                 // top rail of the bank (y = 42)
  ["C2.1", [84, 42], "U1.4"],       // rail on to the supply pin
  ["C1.2", "C2.2"],                 // bottom rail (y = 46)
  ["C1.2", [42, 46]]                // a short free tail for the ground flag
],
"power": [ {"pin": "C1.1", "net": "+3V3"}, {"pin": "C1.2", "net": "GND"}, {"pin": "U1.3", "net": "GND"} ],
"flags": [ [70, 42], [42, 46] ]     // only if check asks for them
```

Capacitors 8 units apart, one rail symbol and one ground symbol for the whole bank.

### Pull-up on a labelled line

MCU pin 20 leaves the right side at `[94, 58]`. The resistor stands above the line with its lower pin **on** the line; the wire ends at that pin and the label starts there.

```json
{"ref": "R1", "lib": "Device:R_Small_US", "value": "4.7k", "at": [112, 56], "text": "left", ...}
"wires":  [ ["U1.20", "R1.2"] ],
"power":  [ {"pin": "R1.1", "net": "+3V3"} ],
"labels": [ {"at": [112, 58], "net": "I2C_SDA", "dir": "right"} ]
```

`text: left` keeps the reference and value clear of the label on the right. Two pull-ups side by side: 8 units apart, the nearer one's line passes under the farther one, so stagger them (first pull-up on the upper line farther out).

### LED with series resistor to ground

MCU pin 14 at `[94, 74]`; resistor and LED horizontal on one line.

```json
{"ref": "R2", "lib": "Device:R_Small_US", "value": "1k",    "at": [112, 80], "rot": 90,  ...},
{"ref": "D1", "lib": "Device:LED_Small",  "value": "GREEN", "at": [122, 80], "rot": 180, ...}
"wires": [ ["U1.14", "R2.1"], ["R2.2", "D1.2"] ],
"power": [ {"pin": "D1.1", "net": "GND"} ]
```

Better still, put the resistor at the pin's own y so the first wire is straight. Check the LED's anode/cathode pin numbers with `{pins: {symbols: "Device:LED_Small", rot: 180}}`.

### Divider with a tap

```json
{"ref": "R3", "lib": "Device:R_Small_US", "value": "100k", "at": [40, 72], ...},
{"ref": "R4", "lib": "Device:R_Small_US", "value": "10k",  "at": [40, 82], ...}
"wires": [ ["R3.2", "R4.1"], [[40, 77], [62, 77], "U1.16"] ],
"power": [ {"pin": "R3.1", "net": "VBAT"}, {"pin": "R4.2", "net": "GND"} ]
```

The tap wire starts in the middle of the R3-R4 wire; the junction dot is added. Instead of the long wire, a label works: `{"at": [40, 77], "net": "VBAT_SENSE", "dir": "right"}`.

### Connector with labels

A pin header whose pins should face left toward the rest of the sheet is rotated 180 (pins of `Conn_01xNN` leave on the left at rot 0; look at `{pins}` to choose).

```json
{"ref": "J1", "lib": "Connector_Generic:Conn_01x04", "value": "UART", "at": [200, 50], "rot": 180, ...}
"power":  [ {"pin": "J1.1", "net": "GND"}, {"pin": "J1.4", "net": "+3V3"} ],
"labels": [ {"pin": "J1.2", "net": "UART_RX"}, {"pin": "J1.3", "net": "UART_TX"} ]
```

Power symbols on side pins get an L-shaped stub; when a rail pin and a ground pin are neighbours give one of them `"stub": 4` so the symbols do not sit on top of each other.

### Crystal with load capacitors

Crystal horizontal, one capacitor under each end, one shared ground. MCU oscillator pins 5 and 6 are on the left side at `[76, 112]` and `[76, 114]`.

```json
{"ref": "Y1",  "lib": "Device:Crystal_Small", "value": "8MHz", "at": [50, 106], ...},      // pins at [48,106] and [52,106]
{"ref": "C10", "lib": "Device:C_Small", "value": "18pF", "at": [44, 110], "text": "left", ...},
{"ref": "C11", "lib": "Device:C_Small", "value": "18pF", "at": [56, 110], ...}
"wires": [
  ["Y1.1", [44, 106], "C10.1"], ["Y1.2", [56, 106], "C11.1"],
  ["C10.2", "C11.2"],
  [[44, 106], [44, 100], [70, 100], [70, 112], "U4.5"],
  [[56, 106], [56, 104], [66, 104], [66, 114], "U4.6"]
],
"power": [ {"at": [50, 112], "net": "GND"} ]
```

Shorter still: put the crystal block right beside the two pins so the two wires are straight. Four-pin crystals (`Crystal_GND24_Small`): the case pins go to the same ground wire.

### Regulator with input and output capacitors

Signal flows left to right: input rail and capacitor at the left, regulator in the middle, output capacitor and rail at the right. The enable pin is wired to the input on the same side.

```json
{"ref": "U2", "lib": "Regulator_Linear:AP2112K-3.3", "value": "AP2112K-3.3", "at": [60, 40], ...},  // VIN 1 and EN 3 left, VOUT 5 right, GND 2 bottom
{"ref": "C6", "lib": "Device:C_Small", "value": "1uF", "at": [40, 44], ...},
{"ref": "C7", "lib": "Device:C_Small", "value": "1uF", "at": [80, 44], ...}
"wires": [
  ["C6.1", [40, 38], "U2.1"], [[48, 38], [48, 40], "U2.3"],
  ["U2.5", [80, 38], "C7.1"]
],
"power": [ {"at": [40, 38], "net": "+5V"}, {"at": [80, 38], "net": "+3V3"},
           {"pin": "C6.2", "net": "GND"}, {"pin": "U2.2", "net": "GND"}, {"pin": "C7.2", "net": "GND"} ],
"nc": ["U2.4"]
```

Read the real pin positions from `{pins}` first; the numbers above assume them.

### Several supply pins side by side

Supply pins 1, 24, 48, 9, 36 on top of an IC at x = 86, 88, 90, 92, 94, tips at y = 98 (all the same net here):

```json
"wires": [ ["U4.1", [86, 96], [94, 96], "U4.36"], ["U4.24", [88, 96]], ["U4.48", [90, 96]], ["U4.9", [92, 96]] ],
"power": [ {"at": [90, 96], "net": "+3V3"} ]
```

Same for a row of ground pins at the bottom: `["U4.23", [90, 164], [92, 164], "U4.8"]` and `{"at": [90, 164], "net": "GND"}`. A pin of the row that belongs to a **different** net (an analog supply behind a ferrite, a backup-battery pin) stays out of the joining wire: take it up 4 units instead of 2 and sideways to its own parts.

## What `plan_check` reports and what to do

| finding | fix |
| --- | --- |
| `pin_unconnected` | wire it, give it a power symbol or label, or list it under `nc` |
| `pin_missing`, `net_split` | a pin the netlist expects on this net is not on it: a wire stops short or a label is misspelt |
| `net_extra`, `net_unexpected` | two nets are joined: a wire runs over a pin, or a label/power name is wrong |
| `net_name` | the net exists but has a different name: label it or use the right power name |
| `wire_over_pin` | end the wire at that pin and start a new one from it, or route around |
| `wire_through_symbol`, `wire_over_text` | re-route, move the part, or move the text with `text` |
| `text_overlap`, `text_over_symbol`, `text_over_pin` | set `text` on the part, lengthen a label `stub`, or move a neighbour 2-4 units; a flag or power symbol whose name lands on a pin needs another spot on its wire |
| `symbol_overlap` | parts too close: use the spacing budgets |
| `power_orientation` | a ground symbol on a top pin (or a rail on a bottom pin): wire sideways and use `at` |
| `needs_pwr_flag`, `flag_not_needed` | add or remove a flag on that net |
| `pin_conflict` | the net is wrong, or the symbol's pin type does not fit this use: SKILL.md, "ERC items you cannot draw away" (`localsym`) |
| `stub_joins` | an automatic stub (power symbol or label on a pin) ends on another wire or pin: change its `stub` (or `drop`), or move the neighbour |
| `wire_end_free` | a wire ends on nothing: finish it on a pin, wire, label, power symbol or flag |
| `global_label` | replace each occurrence with local labels, buses, hierarchical connections or power symbols, then verify connectivity |
| `name_mix` | a local signal shares a power symbol’s name. Use `power` throughout the rail or rename the distinct signal |
| `label_once` | the far end is not labelled yet (fine with `partial: true`), or a typo |
| `no_room` | the blocks do not fit the paper. The message lists every block's size and, when your own `rows` are the cause, an arrangement that does fit. Otherwise tighten the widest and tallest blocks, or reorder `rows` |
| `odd_character` | a character outside plain ASCII in a title, label or note |
| `wire_detour`, `wire_long` (advice) | a part is far from the pin it serves: move it, or use a label at both ends |
| `wire_cross` (advice) | two wires cross without connecting: swap two neighbours, take the outer line around, or use a label; leave it when the alternatives are worse |
| `text_tight` (advice) | two names sit side by side with less than a character between them: move one 2 units (part, power symbol, flag, or `text` on the part) |
| `out_of_bounds` | off the sheet, on the sheet frame (12 mm in from the paper edge) or in the title block |
| `no_mpn`, `no_footprint` | fill in `mpn` / `fp` |
