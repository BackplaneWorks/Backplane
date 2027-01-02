# `altium_write`: offline Altium binary writer (any OS)

Writes `.PcbLib`, `.SchLib`, `.SchDoc`, and `.PrjPcb` from one JSON spec without Altium (verified AD 26.11), reading back pads, pin `end_mils`, parts, and nets. Never writes `.PcbDoc` (use `altium_script` for PCB edits, ERC/DRC, OutJobs, or editing existing schematic objects).

## Rules & batching
- **Order**: `pcblib` → `schlib` → `schdoc` → `project`. **Batch all related footprints, symbols, sheet edits, and project registration into one call.**
- **Paths**: relative to project root. **Coords**: sch = mils Y-up (100 mil grid); fp = mm Y-up, pin 1 top-left (IPC zero).
- **Replace**: matching symbol/footprint names replace in place; untouched entries stay byte-identical. Always verify read-back output.

```json
{
  "pcblib": {"path": "lib/Power.PcbLib", "footprints": [{"package": "sot23", "pins": 5}]},
  "schlib": {"path": "lib/Power.SchLib", "symbols": [{
    "name": "TLV75533PDBV", "description": "500 mA LDO, 3.3 V", "designator": "U?", "footprint": "SOT95P280X145-5N",
    "parameters": {"Manufacturer": "TI", "Manufacturer Part Number": "TLV75533PDBVR"},
    "pins": [{"number":1,"name":"IN","side":"left","type":"power"},{"number":3,"name":"EN","side":"left","type":"input"},
             {"number":5,"name":"OUT","side":"right","type":"power"},{"number":4,"name":"NC","side":"right"},
             {"number":2,"name":"GND","side":"bottom","type":"power"}]}]},
  "schdoc": {"path": "Power.SchDoc", "size": "A4",
    "place": [{"symbol": "TLV75533PDBV", "library": "lib/Power.SchLib", "designator": "U1", "at": [2000, 4000]}],
    "connect": [{"pin":"U1.IN","net":"VBAT"},{"pin":"U1.EN","net":"VBAT"},{"pin":"U1.GND","net":"GND"},
                {"pin":"U1.OUT","net":"3V3","power":"bar"},{"pin":"U1.4","net":"NC"}]},
  "project": "Power.PrjPcb"
}
```

## `pcblib`: `{"path", "footprints": [...], "remove": [names]}`
Generates IPC-7351B nominal lands, silk (0.2 mm copper clearance + pin 1 dot), assembly (Mech 13), courtyard (Mech 15), extruded 3D body (`height`, Mech 13), and IPC name (unless `name` set). Optional: `description`, `height`, `lines: [{layer, from, to, width}]` (`top_overlay`, `mech1`..`mech16`, `top`, `keepout`, …).

| `package` | fields (mm) |
|---|---|
| `chip` | `size` `0201`/`0402`/`0603`/`0805`/`1206`/`1210`/`1812`/`2010`/`2512` (or `body [l,w]` + `terminal`), `kind` resistor/capacitor/inductor |
| `soic`/`sop`/`tssop`/`msop`/`ssop` | `pins` (even), `pitch`, `span` (lead tip-to-tip), `body [w,l]`, `foot` (lead length), `lead` (lead width), `height` |
| `sot23` | `pins` 3/5/6 (JEDEC defaults; overrides allowed) |
| `qfn`/`dfn` | `pins` (or `nx`,`ny`), `pitch`, `body [x,y]`, `term` (terminal length), `lead` (width), `ep [w,h]` (exposed pad, last pin) |
| `header` | `rows`, `pins`/`cols`, `pitch` (2.54), `drill`, `pad` (pin 1 square, along rows) |
| `custom` | `pads: [{number,x,y,w,h,shape: rect|round|roundrect|oct, rotation,hole,slot,plated,layer: top|bottom}]`, `body [w,l]` |

Take dimensions from the datasheet's land pattern or package drawing; any unlisted package uses `custom` with its recommended lands.

## `schlib`: `{"path", "symbols": [...], "remove": [names]}`
Fields: `name`, `description`, `designator`, `comment` (default `name`), `footprint` (name or list; auto-links same-call `pcblib` else `footprint_library`), `parameters`.
Modes: (1) **Pins by side**: `pins: [{number,name,side: left|right|top|bottom,type,part,inverted,clock,hidden,description}]` (100 mil spacing; `{"gap":true,"side":"left"}`; `part` 2,3… multi-part); (2) **Template**: `"template"`: `resistor`|`capacitor`|`inductor`|`diode`(A,K)|`led`; (3) **Pins at points**: `at [x,y]` (wire end), `points left|right|up|down` (away from body), `length` (200) + `shapes: [{kind: rect(from,to)|line(points)|polygon(points)|arc(center,radius,start,end)|ellipse(center,rx,ry)|text(at,text), filled, part}]`.
Pin `type`: `input`, `output`, `io`, `passive` (default), `power`, `open_collector`, `open_emitter`, `hiz`.

## `schdoc`: `{"path", "size", ...}`
Creates (`A4`..`A0`, `A`..`E`, `Letter`, `Legal`, `Tabloid`) or edits in order:
1. `remove`: `{parts:[des], nets:[names], at:[[x,y]]}`
2. `place`: `[{symbol, library, designator, at:[x,y], rotation:0|90|180|270, mirror, part, comment, parameters}]`
3. `set`: `[{part, name, value, visible}]` (`"Comment"` sets comment)
4. `wires`: `[[[x,y],...]]`, `labels`: `[{net,at,rotation}]`, `power`: `[{net,at,style,rotation}]`, `junctions`: `[[x,y]]`, `no_erc`: `[[x,y]]`. Styles: `bar`, `arrow`, `circle`, `wave`, `ground`, `signal_ground`, `earth` (default `ground` for GND, else `bar`).
5. `connect`: `[{pin:"U1.3"|"U1.VIN", net, power, stub}]` — 100+ mil stub + label/power (`"net":"NC"` → no-ERC; GND auto-port unless `"power":false`). Prefer `wires` for nearby pins and `power` for rails; labels for long/cross-sheet runs (`kicad-schematic`).

Grid: 100 mil, ≥500 mil spacing. Pin ends must hit another pin, wire end, or wire vertex.

## `project`, live Altium & limits
`"project": "Board.PrjPcb"` adds written files. If Altium is open locally (`altium` result lines): unsaved target aborts cleanly (save/close it first, or ask the person); clean open target closes/reopens and restores focus; open `.PrjPcb` gets new docs in memory (tell person to save project). **Never** reload via `IServerDocument.DoFileLoad` (duplicates all objects).
Limits: no `.PcbDoc` (use `pcb_update_from_sch.pas`), no `.Designator` footprint text, no pad stacks beyond top/mid/bot, no `IntLib`/`DbLib`. Check crowded text with `viewer_show`.
