# Neutron

A KiCad workbench for agents. Instead of one tool per operation there is one tool that runs a Python script against the
project, and one that finds the calls to use in it. Together their definitions cost about 500 tokens.

| Tool | What it does |
|---|---|
| `neutron_exec(code, dry_run?, timeout_s?)` | Runs Python with `nt` ready to use. Returns the last expression and what changed |
| `neutron_plan(query?, limit?)` | Finds calls and recipes for a task, as signatures. No model, no network |

Experimental. In Backplane it is off until you turn on Settings → Labs → Neutron. Start a new thread after that. At first use Backplane puts
Neutron's Python packages (numpy, shapely, pillow, pymupdf) from PyPI into an environment of its own under the hub's home.

`neutron_plan('guide')` is one page for an agent that starts: which tool for what, how to read, change and check.

## A script

```python
with nt.batch() as b:                       # one write for all of these
    b.place_footprint('U1', 40, 30, rot=90)
    b.route_track('VBUS', ['J1.A4', [22, 18], 'U1.1'], width=0.5)
    b.add_via('GND', 41.2, 33)
nt.check(['craftsmanship', 'power'])
```

- Variables, functions and imports stay for the next call, as in a notebook. They also stay when a script raises; only files are put back.
- A script that changes files is one step to undo (`nt.undo()`), whatever it did.
- If it raises, runs too long or is cancelled, every design file is put back. Other output (pictures, a fab folder) stays.
- Before a write it compares the file with what it read, so somebody else's change is never overwritten.
- Slips are repaired when there is one sensible reading (`vbus` for `VBUS`, `width_mm` for `width`), and a note says so.
- Results are bounded. Lists take `filter`, `limit` and `offset`, and errors are a message, the script's line and a hint.
- ERC and DRC run only when called: they take seconds.
- Zone fills are not recalculated by an edit. The report says when they are out of date, and `nt.fill_zones()` refills them: with KiCad's
  own filler when `kicad-cli` 10 or a Python with `pcbnew` is found, else with a built-in one.
- A script can be run again. A part, stub, label, wire, zone or tagged text that is there already is changed, not added twice.
- A call that cannot do everything keeps what worked and says what did not: the net, the closest point it reached and the pads, tracks or
  keepouts in the way. `atomic=True` asks for all or nothing.

`nt.help()` lists everything and `nt.help('route_track')` explains one call. For what no call covers, `with nt.edit_board() as ast:`
gives the file itself as nested lists. Calls work inside such a block too: they see its changes and it sees theirs.

## Looking and placing

```python
nt.around('U1.26', reach=2, layers='B.Cu')     # parts with courtyards and pads, tracks, vias and keepouts there
nt.place_near({'C5': 'U1.26', 'C6': 'U1.31'}, side='B', reach=2)
```

`place_near` puts each part as close to its pad as it fits, preferably where its pads land on tracks that wait for them, all parts of a call together, clear of courtyards, copper and the board edge by
the project's own clearances. `failed` names what is in the way of the rest.

## Routing by hand and by call

```python
nt.obstacles('F.Cu', [20, 20, 30, 28], exclude_nets='GND')            # what a track there has to avoid
r = nt.route_nets([{'net': 'SDA', 'start': 'U1.5', 'end': 'R3.1'}])   # r['failed'] names what blocks a net
nt.path_length('USB_DP', 'J1.A6', 'U2.3')                             # pin to pin, without stubs and doubled pads
nt.length_match(['D0', 'D1', 'D2'], side='N', corridor=[30, 10, 60, 18])   # each net: matched, unchanged or failed and why
nt.add_net_tie(['VIN', 'SENSE_P'], at='RS1.1')                        # Kelvin tap, on the schematic and the board
nt.fill_zones()
nt.tidy_silkscreen(overflow_to_fab=True)
```

No router puts a via in a pad unless `via_in_pad=True`, and a pour of another net is only cut when there is no other way.

## Recipes

A recipe is a function or script with a name and declared parameters. It is kept in the project under `.neutron/recipes/`, found by
`neutron_plan`, explained by `nt.help` and called like everything else: `nt.<name>(...)`.

```python
def fanout(nt, ic: 'ref', gap=0.5):
    """Vias beside every ground pad."""
    ...
nt.save_recipe('fanout', fanout)            # takes the helpers, imports and plain values it uses along
nt.fanout('U1', gap=0.4)                    # from now on, in every thread
```

Or write the file by hand: in one without a header, every public function whose first parameter is `nt` is a call. A script works too:

```python
nt.save_recipe('decouple', '''
p = nt.pad(f"{ic}.{pin}")
nt.place_footprint(cap, p["x"] + dx, p["y"])
nt.add_via(p["net"], p["x"] + dx, p["y"] + 1)
''', params={'ic': 'ref', 'pin': 'str', 'cap': 'ref', 'dx': {'type': 'number', 'default': 1.5, 'min': 0.5}},
   summary='Put a capacitor beside a supply pin', tags=['power'])

nt.decouple(ic='U1', pin='1', cap='C1')      # or nt.run_recipe('decouple', ...)
nt.run_recipe_batch('decouple', [{'ic': 'U1', 'pin': '1', 'cap': 'C1'}, {'ic': 'U2', 'pin': '8', 'cap': 'C2'}])
```

- Parameters are checked before anything runs: type, range, choices, and that a `ref` or `net` exists.
- A batch is all or nothing. `dry_run=True` runs on a copy and reports what would change.
- `scope='session'` keeps a recipe until the worker ends instead of in the project.
- As a file: a function under `@recipe(params=..., summary=...)`, with `nt` as its first argument.

Built in: `usbc_ft231xq_debug`, `can_fd_isolated`, `t1_1000baset1_frontend`, `stm32g0_core`, `buck_wide_3v3_hotrod`,
`kelvin_shunt_sense`, `sync_sch_to_pcb`, `pcb_dc_drop`, `fab_release`. The circuit ones are starting points: each names what it does
not place, and values and pins must be checked against the datasheets.

## In your own scripts

```python
from neutron import nt                       # the project this folder is in
nt.summary()                                 # each change is one step to undo

import neutron
with neutron.open('lamp.kicad_pcb') as nt:   # the whole block is one step, put back when it raises
    nt.place_near({'C5': 'U1.26'})
```

The same lines work in `neutron_exec`. In a shell, `neutron run fix.py` is `neutron_exec` for a file, and `neutron python tool.py` runs plain
Python that can import Neutron. In Backplane both commands are on an agent's PATH while Neutron is on, and each write to the thread's
project first asks the hub, which takes the document's lock and the turn's snapshot or says who has it. If the hub does not answer,
nothing is written. A copy of the project elsewhere needs no lock.

## Trust

Scripts are ordinary Python running as you. Neutron's own calls refuse a path outside the project (`..`, links, other drives), but a
script can open any file you can. A recipe in a project somebody else wrote is code: read it before you run it. Listing recipes only
reads them.

In Backplane the worker runs inside the thread's sandbox when the thread has one, without credentials in its environment, and needs the
same document locks as any other write.

## Without Backplane

Python 3.11 or newer. Some calls need packages, and say so:

```sh
pip install ./deploy/neutron            # or: pip install numpy shapely pillow pymupdf
python -m neutron --root ~/boards/lamp  # MCP on stdio
python -I deploy/neutron/cli.py --root ~/boards/lamp exec "nt.summary()"
python -I deploy/neutron/cli.py plan route a differential pair
```

| Variable | Meaning |
|---|---|
| `NEUTRON_KICAD_CLI` | The `kicad-cli` to use. Otherwise it is looked for |
| `NEUTRON_PCBNEW_PYTHON` | A Python that can `import pcbnew`, for `nt.fill_zones()`. Otherwise it is looked for |
| `NEUTRON_CACHE_DIR` | Library index and compiled router. Default `~/.cache/neutron` |

It reads and writes KiCad 9, 10 and 10.99 files. `kicad-cli` is needed for ERC, DRC, renders and exports, a C++17 compiler for
`nt.route_nets`, and KiCad 10 with `kicad-python` for `nt.live()`.

## For developers

`neutron/server.py` is the protocol, `runtime.py` runs a script, `host.py` is Neutron in other programs, `sdk.py` is `nt`, `ops.py` the board and schematic operations,
`recipes.py` and `builtin_recipes.py` the recipes, `planner.py` the search and `safety.py` paths, checkpoints and rollback. A host that
declares the experimental capability `neutron/write` is asked before the first write to each file in a run and answers
`{"refused": null}` or why not. Backplane's side is `native/host/src/agents/neutron/`, which embeds this folder.

```sh
python -m pytest deploy/neutron/tests
cargo test --manifest-path native/host/Cargo.toml neutron
```
