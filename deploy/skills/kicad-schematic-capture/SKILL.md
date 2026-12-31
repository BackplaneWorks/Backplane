---
name: kicad-schematic-capture
description: "Draw a KiCad schematic from a known circuit (parts + connections) passing ERC with 0 errors/0 warnings and exact netlist match. Plan blocks in grid units, verify offline with kicad_edit plan_check, apply with plan_apply, audit, render. Use for new capture or full redraw; not part selection or PCB layout."
---

# kicad-schematic-capture

Capture schematics as a **plan** JSON of functional blocks in whole grid units (`1 unit = 1.27 mm / 50 mil`, x right, y **down**; even numbers = 100 mil grid). `kicad_edit` proves netlist, ERC pin types, and geometry offline before touching KiCad, then draws in one commit.

All ops run via `kicad_edit {path, ops}` on root `.kicad_sch` (or a sub-sheet's path—`plan_apply` clears/draws that sheet only). Read-only ops (`pins`, `plan_check`, `audit`, `nets`, `render`) and `localsym` run standalone without opening KiCad. Never hand-write `.kicad_sch`/`.kicad_pro`/`.kicad_sym`. Full op ref: `docs/kicad-edit.md` ("Schematic capture") and `harness_guide("kicad")`.

## Wiring rules (hard)
- **Never use `global_label` on any sheet** (not between blocks, not for power).
- Wire nearby pins, passives, pull-ups/downs, and decoupling directly. Use local `label` for signals between blocks on the same sheet (matching names connect on that sheet only).
- Use `bus` + `bus_entry` breakouts (locally labelled member wires) for SPI, I2C, UART, GPIO banks, address/data, and multi-channel groups.
- Route inter-sheet signals via parent `sheet` pins + matching child `hierarchical_label` (and hierarchical buses).
- Give every rail a KiCad power symbol via `power` (`power:GND`, `power:+3V3`, `power:+5V`, `power:VDD`, `power:VBUS`)—never text labels.
- Plans cover one sheet; reapply buses and sheet interfaces reproducibly after any redraw, then audit/netlist from root.

## Loop (lean & batched)
1. **Expected netlist first**: `NAME: REF.PIN ...` (`-:` unnamed, `#` comments; string, file path, or `{NAME: [pins]}`). Copy brief connections verbatim.
2. **Query pins (never guess)**: batch all non-trivial symbols in one `{pins: ["Lib:Sym", ...]}` call (or `{pins: {symbols, rot, mirror, unit}}`).
3. **Partition 5–10 blocks** in signal-flow order (power entry → regulators → MCU/main IC → peripherals → connectors), main part at `[0, 0]`.
4. **Save `plan.json` beside the schematic and pass by path (`plan: "/abs/.../plan.json"`)** instead of re-sending large inline JSON on every call. Check incrementally with `{plan_check: {plan, expect, partial: true}}`.
5. **Final offline check**: `{plan_check: {plan, expect}}` → `PLAN CLEAN` (`clean: true`). Fix every `text_tight` and easily cured `wire_cross`/`wire_detour`/`wire_long` advice. (`layout: true` shows block sizes/rows; `nets: true` dumps netlist.)
6. **Draw in one commit**: `{plan_apply: {plan, expect}}` (`create: true` for new file; on an existing sheet it clears the old drawing by default—pass `clear: false` to keep it). Refused atomically on any finding.
7. **Verify saved file**: ensure zero `global_label`s → `{audit: {}}` (`AUDIT CLEAN`, 0 ERC errors/warnings) → `{nets: {expect}}` (`NETLIST MATCHES`).
8. **Render only when clean**: `{render: {}}` returns full sheet + zoomed block PNGs. Inspect every image; fix issues in `plan.json` and re-`plan_apply` (avoid ad-hoc `move`/`add` patches that next `plan_apply` wipes).
9. **Report**: path, ERC, netlist match, visual check, and any liberties/pin-type edits.

## Plan schema (read `references/plan-format.md` before your first block)
```json
{
  "paper": "auto", "title": "Board", "rev": "A", "company": "...", "comments": ["summary"],
  "blocks": [{"title": "3V3 LDO", "color": "red",
    "parts": [
      {"ref": "U2", "lib": "Regulator_Linear:AP2112K-3.3", "value": "AP2112K-3.3", "at": [0, 0], "fp": "Package_TO_SOT_SMD:SOT-23-5", "mpn": "AP2112K-3.3TRG1"},
      {"ref": "C6", "lib": "Device:C_Small", "value": "1uF", "at": [-16, 4], "fp": "Capacitor_SMD:C_0603_1608Metric", "mpn": "..."},
      {"ref": "C7", "lib": "Device:C_Small", "value": "1uF", "at": [16, 4], "fp": "Capacitor_SMD:C_0603_1608Metric", "mpn": "..."}],
    "wires": [["C6.1", [-16, -2], "U2.1"], [[-10, -2], [-10, 0], "U2.3"], ["U2.5", [16, -2], "C7.1"]],
    "power": [{"at": [-16, -2], "net": "+5V"}, {"at": [16, -2], "net": "+3V3"}, {"pin": "C6.2", "net": "GND"}, {"pin": "U2.2", "net": "GND"}, {"pin": "C7.2", "net": "GND"}],
    "labels": [], "nc": ["U2.4"], "flags": []}],
  "netclasses": [{"name": "Power 3V3", "color": "red", "nets": ["+3V3"]}, {"name": "I2C", "color": "purple", "nets": ["I2C_*"]}],
  "notes": ["1. U2 makes +3V3 from +5V (600 mA)."]
}
```
- **parts**: `ref`, `lib`, `value`, `at`, `fp`, `mpn`; optional `rot` (0/90/180/270 CCW), `mirror` (`x`/`y`), `unit`, `fields`, `text` (`right`/`left`/`above`/`below`/`split` — set only on collisions).
- **wires**: paths of `"REF.PIN"` or `[x, y]`; auto square corners & junctions; end **at** pins (never run over one); stay inside block.
- **power**: `pin` or `at` + `net`; GND/negative down, rails up; side pins get L-stub (`stub`, `drop`). Top pin can't take GND directly—wire sideways first.
- **labels**: `pin` or `at` (`dir`: `left`/`right`/`top`/`bottom` required with `at`); always local.
- **nc**: unused pins (every pin must be wired, powered, labelled, or `nc`).
- **flags**: `PWR_FLAG` positions only where `plan_check` asks (`needs_pwr_flag`).
- **netclasses / notes / rows / paper**: wildcard `*` colors (`red`, `orange`, `yellow`, `green`, `teal`, `blue`, `purple`, `magenta`, `brown`, `grey`, `#rrggbb`); 4–8 plain-ASCII notes; omit `rows` initially then copy/adjust from `layout: true` (nested list = vertical stack; `"notes"`/`"legend"` allowed); `paper: "auto"` chooses A4 else A3 (on `no_room`, tighten largest blocks).

## Block layout & visual review
- **L→R signal flow**, rails top, GND bottom; place decoupling, crystal, pull-ups, dividers directly beside their pins (a wire wrapping around the IC means wrong side).
- Series parts horizontal on the signal's y; decoupling bank 8 units apart sharing one rail & one GND symbol; join adjacent same-net supply pins 2 units out with one power symbol; pull-ups above line, pull-downs below; labels in pin order with equal stubs (`stub + 0.9 × longest_label + 2` clearance).
- On `render`, fix: distant support parts, avoidable hooks/crossings, colliding text/symbols/wires, stacked power symbols, lopsided rows, unreadable legend.

## `pin_conflict` (ERC)
Verify wiring first. If wiring matches the circuit and the library pin type is wrong (e.g. `bidirectional`/`tri_state` strap tied to a rail), do **not** alter the circuit, add fake flags, or weaken ERC. Create a project-local override before `plan_apply`:
`{localsym: {symbol: "Sensor:SomePart", pins: {"5": "input"}}}` (writes `<project>/<project>.kicad_sym` + `sym-lib-table`; reference `"lib": "<nick>:SomePart"`, and run `{reload_library: "<nick>"}` if KiCad is open). Only make datasheet-backed changes and list them in the report.

## Small edits (non-plan schematics)
Use ordinary `kicad_edit` ops with 1.27 mm grid multiples, `fit: false` on `add`, explicit label `dir`, `{no_connect: [x, y]}`, then `{audit: {}}` and `{nets: {expect}}`.
