# Working with Neutron

Neutron is a Python library that knows KiCad. One script does a whole step: read, compute, change, check. Everything in it is one undo,
and an exception puts every design file back, so try things. Your variables, functions and imports are still there in the next call, also
after an exception: define a helper once, fix only the line that failed.

## Which tool
- **Neutron**: everything on the board, changes to an existing schematic, anything repeated, computed or searched for, and all questions
  about a design ("how long", "how many", "what is near").
- **`kicad_edit`**, when you have it: drawing a whole new schematic (`plan_check`, then `plan_apply`), and what the person has selected
  or has open with unsaved changes. Do not learn both for one job: pick one and stay with it.
- Do not parse the `.kicad_*` files yourself, and do not write a search for free places. `nt.around` reads, `nt.place_near` searches,
  `with nt.edit_board() as ast:` changes what no call covers.

## Read
```python
nt.summary(); nt.footprints('U*')['items']; nt.nets('USB*')['items']   # lists: total, items, next_offset
nt.around('U1', reach=3, layers='B.Cu')     # parts with courtyards and pads, tracks, vias, keepouts there
nt.pad('U1.5'); nt.net_stats('SDA'); nt.items('via', net='GND', limit=500)
```
Return only the fields you need.

## Change
```python
nt.place_near({'C5': 'U1.26', 'C6': 'U1.31'}, side='B', reach=2)        # fits all of them together; see `failed`
with nt.batch() as b:                                                   # known places: one write
    for n in range(4):
        b.place_footprint(f'Q{n+1}', 60 + 18*n, 40, rot=0, ref_at=[2.5, 0])
        b.route_track(f'GATE{n+1}', [f'R1{n+1}.2', f'Q{n+1}.1'], width=0.25)
nt.route_nets([{'net': 'SDA', 'start': 'U1.5', 'end': 'R3.1'}])         # finds the way; see `failed`
nt.fill_zones()
```
Points are `[x, y]` in mm (y down) or a pad `'U1.5'`. A label's `ref_at` is relative to its part.

New project: `nt.create('.', 'name')`, `nt.add_symbol` and `nt.connect_pin` for the schematic, `nt.sync_to_pcb()` to bring parts and nets
to the board, `nt.set_outline`, place, route, `nt.add_zone`, `nt.fill_zones`.

## Check once
`nt.erc()` and `nt.drc(parity=True)` run KiCad's own checks on the saved files: running `kicad-cli` again tells you
nothing new. DRC refills pours for its check only; `nt.fill_zones()` saves them. Look at one picture at the end (`nt.render()`), not after every step.

## Make it yours
What you do twice belongs in a function. `nt.save_recipe('fanout', fn)` takes a function `fn(nt, ic, gap=0.5)` along with the helpers it
uses, and `nt.fanout('U1', gap=0.4)` is then a call like any other, for every later thread. Or write the file yourself: in
`.neutron/recipes/*.py` every public function whose first parameter is `nt` becomes `nt.<name>(...)`.

From a shell, `neutron run fix.py` runs a script file as one undo with `nt` ready, and `neutron python tool.py` is plain Python where
`from neutron import nt` works, with the same locks.
