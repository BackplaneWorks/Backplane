---
name: kicad-schematic-capture
description: "Draw a KiCad schematic from a known circuit (parts + connections) so it passes ERC with 0 errors/0 warnings, matches the netlist exactly and reads like a reference design. Plan each block in grid units, check it offline with kicad_edit plan_check, draw it with plan_apply, audit, render. Use for new schematic capture or a full redraw; not for part selection or PCB layout."
---

# kicad-schematic-capture

Capture a schematic as a **plan**: JSON that describes each functional block in whole grid units. `kicad_edit` proves the plan correct **before** KiCad is touched (netlist, ERC pin types, overlaps), sizes and places the blocks on the sheet, and draws it in one commit. Typing millimetre coordinates for 60 parts straight into `add` ops fails in predictable ways (off-grid pins, labels over parts, unreadable rotated text, missing junction dots, cramped or half-empty blocks); the plan removes those by construction and leaves you the part that needs judgement: how each block is drawn.

Everything below is a `kicad_edit {path, ops}` call on the root `.kicad_sch` (`path`); to draw a sub-sheet, `path` is that sheet's file (`plan_apply` then draws and clears that sheet only). The read-only ops (`pins`, `plan_check`, `audit`, `nets`, `render`) and `localsym` go in a call of their own; they never open the document in KiCad. Never write `.kicad_sch` / `.kicad_pro` / `.kicad_sym` text yourself. The full op reference is in `docs/kicad-edit.md` ("Schematic capture") and `harness_guide("kicad")`.

## Wiring rules

**Never use global labels (`global_label`) on any sheet, including between blocks or for power.**

- Wire nearby pins, passives, pull-ups, pull-downs and decoupling directly. Use conventional local labels (`label`) for individual signals that span a sheet. Matching names connect across blocks on that sheet.
- Use buses (`bus` with `bus_entry` breakouts) for SPI, I2C, UART, GPIO banks, address and data lines, and multi-channel groups. Label each member wire locally.
- Route signals between hierarchical sheets through parent `sheet` pins and matching child `hierarchical_label` items. Use hierarchical buses for groups.
- Give every rail a KiCad power symbol through `power` (for example `power:GND`, `power:+3V3`, `power:+5V`, `power:VDD` or `power:VBUS`). Never name rails with text labels.

A plan describes one sheet. Buses and sheet interfaces require separate KiCad edits. Keep those edits reproducible and reapply them after each redraw, then audit and compare the netlist from the root.

## The loop

1. **Write the expected netlist first**: one net per line, `NAME: REF.PIN REF.PIN ...`, `-:` for a net that needs no name, `#` comments (as a string, a file path, or `{NAME: [pins]}`). If the brief lists the connections, copy them exactly. Every later check compares against it (`expect`).
2. **Look up every symbol that is not a plain two-pin part**: `{pins: ["Lib:Symbol", ...]}` (or `{pins: {symbols, rot: 90, mirror: "x"|"y", unit}}`). It answers each pin's number, name, type, the side it leaves the body from and its offset from the symbol origin in units (y down), plus the body box, for every unit. Never guess a pin's side or position.
3. **Choose the blocks**: one per function, 5 to 10 on a sheet, listed in signal-flow order (power entry first, then regulators, the main IC, peripherals, connectors).
4. **Write the plan one block at a time**, each block in its own coordinates (main part at `[0, 0]`). After each block: `{plan_check: {plan, expect, partial: true}}` and fix what it says. `partial` compares only the parts drawn so far.
5. **Final check**: `{plan_check: {plan, expect}}` must answer `clean: true` (`PLAN CLEAN`). Then work through the advice (`text_tight`, `wire_cross`, `wire_detour`, `wire_long`): it does not block drawing, but each is something a reviewer would mark. Fix every `text_tight` and every other one a small move cures. `layout: true` adds each block's size, `nets: true` the plan's netlist.
6. **Draw**: `{plan_apply: {plan, expect}}` in one call (with `create: true` for a new file: the plan's paper and title block become the file's). It is refused, with the findings and nothing changed, while the plan has any. On an existing sheet it first clears the old drawing (`clear: false` keeps it).
7. **Verify the saved file**. Replace every `global_label` on every sheet using the wiring rules above, even if ERC passes. Then `{audit: {}}` must answer `AUDIT CLEAN` (sheet geometry plus KiCad's ERC at 0 errors, 0 warnings) and `{nets: {expect}}` must answer `NETLIST MATCHES`.
8. **Look at it**: `{render: {}}` gives the full sheet and one zoomed PNG per block. Look at every picture ("Reviewing a drawing"). To fix something, fix the **plan** and `plan_apply` again (it redraws the sheet from scratch).
9. **Report**: path, ERC result, netlist result, what you looked at, liberties taken.

Keep all items the plan supports in the plan. Avoid ad-hoc `move`/`add` patches because the next `plan_apply` undoes them. Keep the plan as a `.json` file beside the schematic and pass its path (`plan: "/abs/.../plan.json"`), so the next session can change and redraw it.

## The plan

Coordinates are **whole units; 1 unit = 1.27 mm (50 mil)**; x grows right, y grows **down**. Each block has its own origin; `kicad_edit` measures what the block contains, draws a titled box around it and places the boxes on the sheet clear of the frame and title block. Use even numbers for part positions (the 100 mil grid).

```json
{
  "paper": "auto", "title": "Board name", "rev": "A", "company": "...", "comments": ["one line on what the board is"],
  "blocks": [
    {"title": "3V3 LDO", "color": "red",
     "parts": [
       {"ref": "U2", "lib": "Regulator_Linear:AP2112K-3.3", "value": "AP2112K-3.3", "at": [0, 0],
        "fp": "Package_TO_SOT_SMD:SOT-23-5", "mpn": "AP2112K-3.3TRG1"},
       {"ref": "C6", "lib": "Device:C_Small", "value": "1uF", "at": [-16, 4], "fp": "Capacitor_SMD:C_0603_1608Metric", "mpn": "..."},
       {"ref": "C7", "lib": "Device:C_Small", "value": "1uF", "at": [16, 4], "fp": "Capacitor_SMD:C_0603_1608Metric", "mpn": "..."}
     ],
     "wires": [ ["C6.1", [-16, -2], "U2.1"], [[-10, -2], [-10, 0], "U2.3"], ["U2.5", [16, -2], "C7.1"] ],
     "power": [ {"at": [-16, -2], "net": "+5V"}, {"at": [16, -2], "net": "+3V3"},
                {"pin": "C6.2", "net": "GND"}, {"pin": "U2.2", "net": "GND"}, {"pin": "C7.2", "net": "GND"} ],
     "labels": [],
     "nc": ["U2.4"],
     "flags": []}
  ],
  "netclasses": [ {"name": "Power 5V", "color": "orange", "nets": ["+5V", "VBUS"]},
                  {"name": "Power 3V3", "color": "red", "nets": ["+3V3"]},
                  {"name": "I2C", "color": "purple", "nets": ["I2C_*"]} ],
  "notes": [ "1. U2 makes +3V3 from +5V (600 mA).", "2. ..." ]
}
```

- **parts**: `ref`, `lib`, `value`, `at`, `fp` (footprint), `mpn`; optional `rot` (0/90/180/270, counter-clockwise), `mirror`, `unit` (multi-unit symbols: one entry per unit, same `ref`), `fields`, `text` (`right`, `left`, `above`, `below`, `split`: where the reference and value go; set it only where `plan_check` reports a text collision).
- **wires**: each is a path of points; a point is `"REF.PIN"` or `[x, y]`. Two points not in line get a square corner. Junction dots are added for you. A wire ends **at** a pin, never runs over one. Draw each stretch once. Wires stay inside their block.
- **power**: a power symbol on a pin (`pin`) or at a point on a wire (`at`). Ground and negative rails point down, everything else up; a side pin gets a short L-shaped stub (`stub`, `drop`). A top pin cannot take a ground symbol directly: wire it sideways and put the symbol `at` that point. Any net name works and becomes the net's name.
- **labels**: on a pin or at a point (`dir`: `left`/`right`/`top`/`bottom`, needed only with `at`). These are always local, including across blocks. Use `power` for rails.
- **nc**: pins intentionally unused. Every pin must be wired, powered, labelled or listed here.
- **flags**: `PWR_FLAG` positions; `plan_check` says exactly which nets need one (`needs_pwr_flag`). Add none it does not ask for.
- **netclasses**: wire and label colour by net name (`*` wildcard); a colour legend is drawn for you.
- **notes**: 4 to 8 short numbered sentences a reviewer wants next to the circuit. Plain ASCII.
- **rows** (optional): leave it out at first; `plan_check` searches arrangements that keep the blocks in their listed order and answers the one it took. To change the page, copy the answered `rows` into the plan and rearrange (a nested list stacks blocks in one column; `"notes"` and `"legend"` may be named).
- **paper**: `auto` takes A4 if everything fits, else A3. On `no_room`, tighten the largest blocks first (the message lists every block's size).

Colors: red, orange, yellow, green, teal, blue, purple, magenta, brown, grey, or `#rrggbb`.

`references/plan-format.md` has every field, **worked patterns** (decoupling bank, crystal, LED + resistor, divider, pull-up, regulator, connector, joined supply pins) and what each finding means. Read it before your first block.

## Drawing a block well

- **One story per block, left to right**: in on the left, main part in the middle, out on the right. Rails on top, ground at the bottom.
- **Support parts sit at the pins they serve**: decoupling beside the supply pins, crystal beside the oscillator pins, pull-ups on their line, a divider next to the pin that reads it. A wire that travels around the main part means the support part is on the wrong side.
- **Series parts on the signal's own line**, rotated horizontal at the pin's y so the wire is straight.
- **Decoupling as a bank**: capacitors 8 units apart, one wire to the rail, one to a single ground symbol.
- **Several supply pins side by side**: join them 2 units out from the tips, one power symbol on that wire.
- **Space from the pin table**: beside an IC side with labels leave `stub + 0.9 x longest label + 2` units before the next part.
- **Pull-ups above the line, pull-downs below. Labels in pin order**, stubs equal. Use the brief's net names exactly.

## ERC items you cannot draw away

`plan_check` reports `pin_conflict` when two pin types on one net make KiCad's ERC complain (it uses KiCad's own pin-type table). First check the net against the circuit: usually a wire is wrong. If the net is right, the cause is the library symbol's pin type, typically a `bidirectional` or `tri_state` strap pin tied to a rail.

Do **not** silence it by changing the connection, adding or dropping parts or flags, or editing the project's ERC settings. Make a project copy of the symbol with the pin typed for this use:

`{localsym: {symbol: "Sensor:SomePart", pins: {"5": "input"}}}`

It writes `<project>/<project>.kicad_sym` (or `nick`) and the project's `sym-lib-table`; use `"lib": "<nick>:SomePart"` in the plan. Do it **before** `plan_apply`, and if KiCad already has the project open follow with `{reload_library: "<nick>"}`. Change only what the datasheet supports and list every changed pin with its reason in your report.

## Reviewing a drawing

On the `render` pictures, look for: a part far from the pins it serves, wires that hook or cross where a small move would not; text over text, wires or symbols; stacked power symbols; uneven spacing or a block much bigger than its neighbours (rearrange `rows`); every rail and bus coloured and the legend readable. Ask of each block: would this pass as a page from the IC vendor's reference design? If not, change the plan.

## Small edits to an existing schematic

For a few changes to a schematic that was not drawn from a plan, use `kicad_edit`'s ordinary ops: give millimetres that are multiples of 1.27, pass `fit: false` on `add` to keep your positions, give a label's `dir` (the way its text runs, away from the part), and `{no_connect: [x, y]}` for unused pins. Then `{audit: {}}` and `{nets: {expect}}` all the same.
