Edit, read or make a KiCad board or schematic. Backplane takes the lock, opens the document (never ask the person to), runs `ops` in order in one commit, refills pours, saves, and answers what KiCad's DRC/ERC now says that it did not before. Prefer it to kicad_ipc; never write KiCad files as text or by script. Lengths mm, angles degrees, layers as F.Cu, parts by reference (R3), pins as U1.4.

Only the common ops are here. For any other op or key send {ops: [{describe: "<op>"}]} first (offline, no path, no document): {describe: true} lists every op, {describe: "add.zone"} one item. A key not listed for an op is refused and the whole call is dropped.

refs = "R3", ["R3", "C5"] or {kind, ...match}. Match any row key: text takes * and ?, a list is any-of, near: [x, y, radius].
Board kinds: footprint, pad, track, arc, via, zone, text, shape, net. Schematic kinds: symbol, wire, label, text, junction, no_connect, sheet. There are no others: every net label is kind label, a power port is kind symbol.

Board or schematic:
- {find: {kind, ...match}}
- {move: refs, by: [dx, dy] | to: [x, y], rot?}: position and rotation only; the side is flip
- {set: refs, value | fields | footprint | width | ...}: row keys
- {delete: ids or {kind, ...match}}: a kind alone is refused; for all of a kind match everything: {delete: {kind: "track", net: "*"}, optional: true} (optional: matching nothing is no error)
- {add: [items], sheet?}

Add on a board: {track: {from, to, width, layer, net}}, {via: {at, size, drill, net}}, {zone: {net, layers, outline}}, {shape: ...}, {text: ...}.
Add on a schematic: {symbol: {lib: "Device:C", ref, value, at, rot?, footprint?, fields?, pins?: {"1": "+3V3"}}}, power port {symbol: {lib: "power:GND", at}}, {wire: ["U7.2", [x, y], "C11.1"]}, {label: {text, at, type: "local" | "hier", dir}}, {junction: [x, y]}, {no_connect: [x, y]} (one item per point; a pin "U1.7" works too), {sheet: ...}.

Board:
- {flip: refs}: to the other side; an op of its own with no other key: [{flip: "D1"}, {move: "D1", to: [10, 20], rot: 90}]
- {route: nets or refs, width?, layers?, ripup?}: finds the tracks itself; never work out track coordinates
- {place: {"C5": "U1.26"}, within: 2}: next to that pin
- {place_board: {fixed: [refs]}, dry_run: true}: a whole new board; read layout-placement and describe it first
- {rule: {name, condition: "A.NetClass == 'HV'", constraints: [{type: "clearance", min: 0.2}], layer?, severity?}}: constraints is a list, each with a type and min, opt or max as numbers in mm
- {netclass: {name, clearance, track_width, via_diameter, via_drill, diff_pair_width, diff_pair_gap, patterns: ["/USB*"]}}
- {place_footprint: {lib: "Lib:Name", at, ref}}, {import_netlist: true}, optimize, refill, check, stackup

Schematic: plan_check, plan_apply, audit, nets, render, pins, localsym (kicad-schematic-capture skill).
Files and libraries: page_settings, title_block, reload_library: "MyLib", lib_search, lib_inspect, lib_table, lib_save, lib_import, revert, close, ipc.

A failed op drops the call's item changes; rules, net classes and library changes stay. `check.new` empty: this edit added no finding. saved: false comes with not_saved. If the person is working there the answer says on what: ask if it touches that, else repeat with person_seen: true.
