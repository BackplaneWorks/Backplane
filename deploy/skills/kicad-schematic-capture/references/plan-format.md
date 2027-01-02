# `plan.json`: schema, worked patterns & `plan_check` findings

Units: **whole grid units = 1.27 mm (50 mil)**, x right, y **down**. `{pins: "Lib:Symbol"}` returns pin offsets in these units (`pin_pos = part.at + offset`). Pass inline or by absolute path (`plan: "/abs/plan.json"` — preferred to avoid re-sending large JSON). Unknown keys anywhere are rejected by name.

## Top-level keys
| Key | Meaning |
|---|---|
| `paper` | `auto` (A4 if fits, else A3), `A4` (234×165), `A3` (330×233), `A2` (467×330) |
| `title`, `rev`, `company`, `date`, `comments` | Title block (`date` defaults today; `comments` ≤9 lines) |
| `blocks` | `[{"title", "color", "parts", "wires", "power", "labels", "nc", "flags"}]` |
| `rows` | Optional row layout top→bottom; nested list stacks vertically; `"notes"`/`"legend"` allowed |
| `netclasses` | `[{"name", "color", "nets": ["+3V3", "I2C_*"]}]` (wire/label colors + legend) |
| `notes` | Plain-ASCII list under `DESIGN NOTES` |
| `legend` | `false` to omit color legend |

## Blocks & parts
- **Blocks**: local coords (main part at `[0, 0]`, negatives allowed). Box is auto-sized (+4 margin, +7 top for title, clears 89×30 bottom-right title block). Points: `"REF.PIN"` (block-local) or `[x, y]`. `{plan_check: {plan, layout: true}}` reports block sizes & `rows`. (Legacy sheet-coord `box` plans still work; don't mix.)
- **Parts**: `{"ref","lib","value","at":[x,y],"rot":0|90|180|270,"mirror":"x"|"y","unit":1,"fp","mpn","fields":{},"text":"right"|"left"|"above"|"below"|"split"}`.
  - `at`: even ints (100 mil grid). `rot`: CCW; `mirror` applied after `rot` in sheet space (`"y"` flips L/R, `"x"` flips T/B) — always verify with `{pins}`.
  - Multi-unit: one entry per unit (same `ref`/`lib`, power unit included; `value`/`fp`/`mpn` on one suffices).
  - `text` defaults: vertical 2-pin `right`, horizontal `split`, IC library default (rotated/mirrored IC `above`). `fp` and `mpn` required on every part.
  - 2-pin `Device:*_Small` pins are ±2 units from origin (`rot 0`: 1=`[0,-2]`, 2=`[0,+2]`; `rot 90`: 1=`[-2,0]`, 2=`[+2,0]`; confirm diodes/LEDs with `{pins}`).

## Wires, power, labels & flags
- **wires**: `[["C1.1","C2.1"], ["C2.1",[84,42],"U1.4"], [[40,77],[62,77],"U1.16"]]`. Auto square corners & junction dots (crossings don't connect). End **at** pin tips (never over a pin); no collinear overlaps; avoid symbol bodies/text.
- **power**: `[{"pin":"C1.2","net":"GND"}, {"pin":"U3.2","net":"GND","stub":3,"drop":2}, {"at":[40,38],"net":"VBUS"}]` or short map `{"C1.2":"GND"}`. Ground/negative rails point down, others up; side pins use an L-stub (`stub` & `drop` default to 2). Uses `power:<net>` if present else generic rail symbol. Leave 4 units free above rails / below GND.
- **labels**: `[{"pin":"U1.1","net":"UART_TX","stub":4}, {"at":[112,58],"net":"I2C_SDA","dir":"right"}]` or short map `{"U1.1":"UART_TX"}`. Text length ≈ `0.9 × chars` units. **Never `global_label`** (`"global": true` rejected). Always local; match names on both ends; rails use `power`, never labels. Buses (`bus`/`bus_entry`) & hierarchical interfaces (`sheet`/`hierarchical_label`) are applied via separate KiCad ops outside `plan.json` and re-checked with `audit` + `nets`.
- **flags**: `[x, y]` on a **free wire stretch** (not on a power-symbol pin, 4 units free above), only for nets flagged `needs_pwr_flag`.

## Worked patterns (block-local units)

**Decoupling bank** (8 units apart, shared rail & GND; `U1.4` VCC top `[84,54]`, `U1.3` GND bottom):
```json
"parts":[{"ref":"C1","lib":"Device:C_Small","value":"100nF","at":[48,44],"fp":"...","mpn":"..."},
         {"ref":"C2","lib":"Device:C_Small","value":"1uF","at":[56,44],"fp":"...","mpn":"..."}],
"wires":[["C1.1","C2.1"],["C2.1",[84,42],"U1.4"],["C1.2","C2.2"],["C1.2",[42,46]]],
"power":[{"pin":"C1.1","net":"+3V3"},{"pin":"C1.2","net":"GND"},{"pin":"U1.3","net":"GND"}],
"flags":[[70,42],[42,46]]
```

**Pull-up on labelled line** (`U1.20` right `[94,58]`; stagger adjacent pull-ups 8 units apart):
```json
"parts":[{"ref":"R1","lib":"Device:R_Small_US","value":"4.7k","at":[112,56],"text":"left"}],
"wires":[["U1.20","R1.2"]],"power":[{"pin":"R1.1","net":"+3V3"}],
"labels":[{"at":[112,58],"net":"I2C_SDA","dir":"right"}]
```

**LED + series resistor** (horizontal on pin y; verify LED polarity with `{pins}`):
```json
"parts":[{"ref":"R2","lib":"Device:R_Small_US","value":"1k","at":[112,80],"rot":90},
         {"ref":"D1","lib":"Device:LED_Small","value":"GREEN","at":[122,80],"rot":180}],
"wires":[["U1.14","R2.1"],["R2.2","D1.2"]],"power":[{"pin":"D1.1","net":"GND"}]
```

**Voltage divider** (midpoint tap auto-junctions, or replace long wire with local label at `[40,77]`):
```json
"parts":[{"ref":"R3","lib":"Device:R_Small_US","value":"100k","at":[40,72]},
         {"ref":"R4","lib":"Device:R_Small_US","value":"10k","at":[40,82]}],
"wires":[["R3.2","R4.1"],[[40,77],[62,77],"U1.16"]],
"power":[{"pin":"R3.1","net":"VBAT"},{"pin":"R4.2","net":"GND"}]
```

**Connector** (`rot: 180` faces pins right; stagger adjacent rail/GND `stub: 4` if needed):
```json
"parts":[{"ref":"J1","lib":"Connector_Generic:Conn_01x04","value":"UART","at":[200,50],"rot":180}],
"power":[{"pin":"J1.1","net":"GND"},{"pin":"J1.4","net":"+3V3"}],
"labels":[{"pin":"J1.2","net":"UART_RX"},{"pin":"J1.3","net":"UART_TX"}]
```

**Crystal + load caps** (4-pin `Crystal_GND24_Small` case pins join same GND wire; align to MCU osc pins if close):
```json
"parts":[{"ref":"Y1","lib":"Device:Crystal_Small","value":"8MHz","at":[50,106]},
         {"ref":"C10","lib":"Device:C_Small","value":"18pF","at":[44,110],"text":"left"},
         {"ref":"C11","lib":"Device:C_Small","value":"18pF","at":[56,110]}],
"wires":[["Y1.1",[44,106],"C10.1"],["Y1.2",[56,106],"C11.1"],["C10.2","C11.2"],
         [[44,106],[44,100],[70,100],[70,112],"U4.5"],[[56,106],[56,104],[66,104],[66,114],"U4.6"]],
"power":[{"at":[50,112],"net":"GND"}]
```

**LDO regulator** (L→R: VIN/C_in left, EN tied to VIN, VOUT/C_out right, GND bottom):
```json
"parts":[{"ref":"U2","lib":"Regulator_Linear:AP2112K-3.3","value":"AP2112K-3.3","at":[60,40]},
         {"ref":"C6","lib":"Device:C_Small","value":"1uF","at":[40,44]},
         {"ref":"C7","lib":"Device:C_Small","value":"1uF","at":[80,44]}],
"wires":[["C6.1",[40,38],"U2.1"],[[48,38],[48,40],"U2.3"],["U2.5",[80,38],"C7.1"]],
"power":[{"at":[40,38],"net":"+5V"},{"at":[80,38],"net":"+3V3"},{"pin":"C6.2","net":"GND"},{"pin":"U2.2","net":"GND"},{"pin":"C7.2","net":"GND"}],
"nc":["U2.4"]
```

**Joined supply pins** (2 units out from tips; take distinct rails like VDDA/VBAT 4 units out separately):
```json
"wires":[["U4.1",[86,96],[94,96],"U4.36"],["U4.24",[88,96]],["U4.48",[90,96]],["U4.9",[92,96]]],
"power":[{"at":[90,96],"net":"+3V3"}]
```

## `plan_check` findings
| Finding | Fix |
|---|---|
| `pin_unconnected` | Wire, `power`, `label`, or add to `nc` |
| `pin_missing`, `net_split` | Wire stops short or label typo vs `expect` |
| `net_extra`, `net_unexpected` | Unintended join: wire over pin or wrong label/power name |
| `net_name` | Rename label/power to match `expect` |
| `wire_over_pin` | Split wire at the pin or route around |
| `wire_through_symbol`, `wire_over_text` | Reroute, move part, or adjust `text` |
| `text_overlap`, `text_over_symbol`, `text_over_pin` | Set `text`, increase `stub`, move neighbour 2–4 units, or relocate flag/power on wire |
| `symbol_overlap` | Increase spacing |
| `power_orientation` | GND on top pin (or rail on bottom): wire sideways and use `at` |
| `needs_pwr_flag`, `flag_not_needed` | Add/remove flag on that net |
| `pin_conflict` | Fix bad wire, else project-local `localsym` override (`SKILL.md`) |
| `stub_joins` | Auto stub hits wire/pin: adjust `stub`/`drop` or move neighbour |
| `wire_end_free` | Terminate on pin, wire, label, power, or flag |
| `global_label` | Replace with local label, bus, hierarchical label, or `power` |
| `name_mix` | Signal shares power net name: use `power` throughout or rename signal |
| `label_once` | Missing far-end label (ok with `partial: true`) or typo |
| `no_room` | Tighten largest blocks or reorder `rows` (message lists sizes) |
| `odd_character` | Use plain ASCII in titles/labels/notes |
| `wire_detour`, `wire_long` *(advice)* | Move part nearer its pins or label both ends |
| `wire_cross` *(advice)* | Swap neighbours, route outside, or label (leave if cleaner) |
| `text_tight` *(advice)* | Move part/power/flag/`text` 2 units |
| `out_of_bounds` | Keep inside sheet frame (12 mm margin) and clear of title block |
| `no_mpn`, `no_footprint` | Populate `mpn` and `fp` |
