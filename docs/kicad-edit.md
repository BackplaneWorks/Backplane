# kicad_edit: a KiCad edit in one call

An agent's turn costs tokens per request: every request carries the whole context again (about 40 thousand tokens
before the first tool call). Over `kicad_ipc` a small edit took 15 to 38 requests: find the tool, hit the lock, open
the document, read items (a footprint is 15 to 90 KB of JSON; a 94-part board's footprints are 1.8 MB), begin a
commit, update, end it, save, then re-read the file to check. `kicad_edit` is the same edit as one request.

`kicad_edit {path, ops, create?, message?, save?, show?}` (`native/host/src/kicad/kedit.rs`; the MCP glue is
`Agents::tool_kicad_edit` in `agents/design.rs`). The hub:

1. takes the document's lock for the thread when nobody holds it (as `lock_acquire` would; released at the turn's end);
2. opens the board or schematic `path` names if it is not open;
3. runs `ops` in order, the item changes inside one commit (`message` is its name in KiCad's undo history);
4. ends the commit, refills the pours affected by the edits, saves (the
   save is committed to main like any `SaveDocument`) and turns the person's viewer to the document (`show: false`
   leaves it);
5. answers with what KiCad's own check now says that it did not say before the edit (`check`, below).

A new symbol is first placed by KiCad from its library (`PlaceSymbolFromLibrary`), in a commit that is dropped, and the
real one is that item whole: its reference and value where the library has them, and KiCad's own definition, without
which a symbol that extends another (`AMS1117-3.3`) saves as a library mismatch. `Footprint`, `Datasheet` and
`Description` are a symbol's own fields, never user fields (KiCad answers OK to a Footprint user field and does not
write it).

Before creating files (`create`) or sending any KiCad IPC command, the hub validates the entire `ops` array locally
(`kedit/batch.rs`: verbs, document kind, selector filters, and settable keys/types), so a late schema typo never leaves
partial commits or stray files behind. `delete` accepts `optional: true` (on the op or inside the selector) to return
`{deleted: 0}` on zero matches and skip `IDS_NONEXISTENT` by UUID without aborting the batch, while still enforcing the
filter guard (`delete needs more than a kind`, ignoring non-filter keys such as `limit`, `fields`, `raw`, and `optional`).

When an op fails, the driver asks KiCad to drop the active commit. A confirmed rollback also
discards refill requests from those edits. Raw `CreateItems`, `UpdateItems` and `DeleteItems`
participate in the item commit. If recovery drops them, the split report includes them in
`dropped_ops` at their original indices. Immediate changes such as net classes, custom rules,
refills, netlist imports, page settings, title blocks and library reloads survive the rollback.
The error names those changes and any raw commands that applied outside the commit.
KiCad shows a commit's changes only once it
ends, so a `find` after a change ends the commit so far (its rows are the document as changed), and so does a `set` or
`move` after a change KiCad does not show until then (an add, a placement, a raw write, or an update of a footprint it
picks again: a move after a swap). A later failure keeps the committed changes. Unless `save: false`,
recovery runs pending zone refills before saving. If a refill fails, recovery leaves the edits open
in KiCad and reports `committed_saved: false`. Refill and save without replaying the committed edits.
An unchanged stackup schedules no refill or save. Live stackup writes apply outside the item
commit. If KiCad cannot confirm a commit, rollback, layer change or physical stackup, recovery
skips saving, sets `replay_unsafe: true` and omits `dropped_ops`. This also covers a batch that
fails between raw `SetBoardEnabledLayers` and `UpdateBoardStackup` commands. Inspect the open
document, including the enabled layers and physical stackup after a resize, before saving or retrying.
The error JSON includes structured resumable fields
(`committed_through`, `failed_op`, `committed_saved`, `dropped_ops` excluding already-applied non-transactional ops and
already-committed new sheets, `dropped_op_indices`, `partial_results`). When `place_footprint` carries post-placement
fields (`ref`, `value`, `fields`), it commits the staged placement before sending `UpdateItems` (avoiding KiCad's
`ISC_NONEXISTENT` on uncommitted `BOARD_COMMIT` additions) and rolls back on update failure; if rollback or commit-end
status is incomplete or deferred, the error sets `replay_unsafe: true` with `retained_ids` and omits `dropped_ops` so
callers inspect the document instead of replaying blindly.

The answer is `{results: [one per op], saved, check, nets, shown}`. A change answers with the items as they now are (24
at most, else their count), so nothing is read again to check it.

## New files

An agent starting a project had no way in: `kicad_edit` opened only what was there, so the first schematic was written
by a Python script emitting S-expressions. Now the first file is made by the call that fills it
(`native/host/src/kicad/knew.rs`; `Agents::kicad_create` in `agents/design.rs`).

`kicad_edit {path, create, ops?}`. `create` is `true` or the new file's settings:

| Key | What it sets |
|---|---|
| `paper`, `portrait` | `A5` to `A0`, `A` to `E`, `USLetter`, `USLegal`, `USLedger` (any case; `letter`, `legal`, `tabloid`), or `[w, h]` in mm. A4 when not given. |
| `title`, `date`, `rev`, `company`, `comments: [...]` | The title block (nine comments at most). |
| `layers`, `thickness` | A board: copper layers (2, or an even count to 32) and the board's thickness (1.6), with a stackup of FR4, 35 um copper, prepreg outside and cores between. |
| `size: [w, h]`, `at: [x, y]` | A board: a rectangular outline on Edge.Cuts, its top left corner at `at` (`[100, 100]`). |

What is written, before KiCad is asked to open anything:

- `path` itself, a `.kicad_sch` or `.kicad_pcb` in KiCad 10.0's file format (schematic 20260306, board 20260206: every
  KiCad 10 reads it; the call's save rewrites it in the running KiCad's own);
- `<name>.kicad_pro` beside it when the folder has no project file: its name, the root sheet, and design rules a
  common board service makes (0.15 mm track and clearance, a 0.2 mm Default class with 0.6/0.3 vias). KiCad fills in
  the rest when it loads it.

One project to a folder, its board and root schematic named like it: a board or schematic of another name in a
project's folder is refused, a schematic with the way to make a sub-sheet instead. Then `ops` run on the new document
as on any other (the lock, one commit, the save, the check), and the answer carries `created: [the files]`. Without
`ops` the files are made and nothing else.

**It never overwrites.** A `path` that exists is refused before anything is written or locked (`knew::plan`), whatever
else the call asks, and the answer says to send the call without `create`. Every file is opened with `create_new`
(O_EXCL), so a file that appeared since is the filesystem's refusal too, and a project file written a moment before is
removed again (`knew::write_new`). Creation is held to what any write is: refused on a copy hub and in a review, the
turn's snapshot first, the document's lock taken (a document another thread holds is not created under it). A call
whose ops fail after the files were made says so: they stay, and the ops are sent again without `create`. A `path`
that does not exist, without `create`, is refused with the way to make it (before, KiCad's own open error).

### A hierarchical sheet

A sub-sheet's file is never a `create`: KiCad makes it when its sheet symbol is added.
`{add: [{sheet: {name, file, at, size?, pins?, parent?, page?, paper?, portrait?, title?, date?, rev?, company?, comments?}}]}`:
a box at `at` (its top left corner; `size` made to fit the pins when left out), the sheet's name above and its file
below, and each pin on the 2.54 mm grid down the side it names (`side: left|right|top|bottom`, `type:
input|output|bidirectional|tri_state|passive`). It goes on the op's `sheet` (or its own `parent`), else the root. The
answer is the sheet's row with each pin's place, which is what a wire in the sheet above joins.

New sheets are made first and end the call's commit so far, as a `find` does, so the same op's other items and the ops
after it can draw in them (`sheet: "Power"`): a schematic, a sheet, the wires to its pins and the sheet's contents are
one call. What fails after that keeps the sheets (saved, with what came before them), and the error says not to add
them again. `paper` and the title block of a new sheet are set over the API once the sheet is in the hierarchy
(`SetPageSettings`, `SetTitleBlockInfo` on its sheet path).

`file` is a new `.kicad_sch` below the folder of the sheet above (`power.kicad_sch`, `sheets/power.kicad_sch`; no `..`,
no absolute path, no variables). **A file that exists is refused**: KiCad's API gives a new sheet symbol an empty sheet
of that name without reading the file, and the save would write the empty sheet over it. So is a name another sheet
beside it has, and two new sheets of one file.

KiCad (bp.13.5, `api_handler_sch.cpp`) resolves a new sheet's relative file name against the *file* of the sheet
above, not its folder (`demo.kicad_sch/power.kicad_sch`), and the save of that sheet then fails ("failed to save
schematic"). So KiCad is given the file's whole path, which it takes as it is, and the symbol's `Sheetfile` is set to
the name as asked in a commit of its own right after (an update changes the symbol's fields, never the sheet's file).
If that update is refused the new sheets are removed again rather than left naming a whole path. A KiCad that
resolves the name rightly behaves the same under this.

`test/kipc_bench/create_e2e.sh HUB RUNTIME` builds a project from an empty folder against a real KiCad (no model):
the schematic, two sheets, the board, every refusal with the files byte for byte as they were, and `kicad-cli sch erc`
and `pcb drc` on the result.

## Imported designs

JLC EDA / EasyEDA designs (issue #2417) and other tools' come in through KiCad's own importers, run headless by
`kicad-cli import` (the runtime's command that makes a project from one or more non-KiCad files). Backplane parses and
translates nothing itself (`native/host/src/kicad/kimport.rs`; `Agents::kicad_import` in `agents/design.rs`).

`kicad_edit {path: "<root>/boards/<name>/<name>.kicad_pro", import: "<file>"}`, no `ops`, no `create`:

| Source | What KiCad reads |
|---|---|
| EasyEDA / JLC EDA Std | a schematic or board `.json` export, a zipped backup of the project |
| EasyEDA / JLC EDA Pro | `.epro`, a zipped project; `.epro2` (Pro v3) |
| Others | whatever `kicad-cli import` detects: Altium, Eagle, CADSTAR, P-CAD, PADS, ... |

- **Never over anything.** The project's folder must not be there or be empty. kicad-cli writes into a hidden staging
  folder beside it (`.<name>.import-<id>`), which becomes the project's folder by one rename once the import is whole;
  a failed import, or a folder that gained files meanwhile, leaves nothing behind.
- **One project to a folder, its board named like it.** A Pro project keeps several boards, each written under its own
  name. The one whose footprints carry most of the schematic's references (then most footprints) is renamed
  `<name>.kicad_pcb`, with its `.kicad_dru`; the others stay beside it. The importer's `*-lib-table.bak` are dropped.
- The parts go to project libraries beside the design (`<board>-import-fps.pretty`, `<source>-import-syms.kicad_sym`),
  listed in the project's library tables by `${KIPRJMOD}`.
- The answer: `project`, `schematic`, `sheets`, `board`, `other_boards`, `libraries`, `notes` (what the importer said:
  substituted fonts, footprints kept in several versions) and `erc`/`drc` counts from kicad-cli (`check: false` skips
  them). An imported design keeps the source's rules, so its check is a starting point, not a verdict. The files are
  committed to main as a save is, and the schematic (else the board) is shown.

An attached file reaches the agent as a path; the system prompt's project section says to import a JLC EDA file this
way. Export to JLC EDA is not done.

## The geometry is the hub's

An agent asked to route seven nets through a file wrote a clearance search in Python first; asked through the old
`kicad_edit` it did the same and then sent the tracks. These ops do that work (`native/host/src/kicad/kroute.rs`, pure
and tested without a KiCad; the driver in `kedit.rs` feeds it KiCad's own items):

- **`route`.** The board as shapes: pads (round-rect corners exact), tracks, arcs, vias, holes, copper drawn as
  graphics, the board's edge and board or footprint keepouts, each with its layers and net. KiCad supplies
  footprint zone outlines in the local coordinates of the placed instance, with flips already applied to the geometry
  and layer set. For footprints with routing keepouts the router reads the live instance scales once via
  `SaveDocumentToString` in memory. It matches UUIDs, then scales, rotates and translates both the outer
  boundary and the cutouts. If it cannot verify a scale, it stops before routing or ripping up traces. On signal layers
  it protects other nets' pours during search and straightening, using each layer's fill and cutouts or its outline
  before refill. A completed layer fill with all its islands removed leaves that layer open to routing.
  Curved boundaries, including full circles, use a 0.001 mm target chord tolerance. Clearance includes the calculated error
  bound even when an arc reaches the subdivision cap. Tracks and vias keep the larger of the zone and net clearances.
  At a foreign signal-layer pour, both mechanical vias and microvias also keep the board's
  hole clearance from the drill edge to the pour.
  The router groups touching copper. A pour connects same-net items that touch the same copper island, even
  when a pad only partly overlaps the copper at a cutout. For this check the router uses the actual circular
  arcs of tracks and cutouts, the chamfered edges of pads and the rounded corners of copper graphics.
  On an unfilled rounded rectangle only the stroke conducts. Each layer uses the padstack geometry on that
  layer, including the diameter of each via and the rotated and offset primitives of custom pads.
  Tracks on other nets keep the board's hole clearance from plated drills and slots, even when the
  pad copper is offset. A mechanical via drill also keeps the board's hole-to-hole minimum on its own net.
  With start/end-only rings the router connects only on the drill's end layers. For rings that depend
  on connectivity, it checks KiCad's fill result on that layer before treating a pour as a connection.
  For complex primitives such as ellipses and
  Bézier curves the router reserves a bounding area for clearance. Such bounds cannot establish connectivity.
  An unfilled outline protects other nets but
  cannot establish connectivity. Use `{refill: true}` for unfilled pours already present on the board.
  Edits to copper, zones, board edges, Margin graphics or clearance rules schedule a refill.
  Footprint and board title block edits also schedule a refill because copper text anywhere on
  the board can reference their values through `${R1:VALUE}` or `${TITLE}`.
  A zone change can affect overlapping pours, so the refill covers
  those too. Before routing, the harness commits earlier edits in the batch, runs any pending refill and
  reads the current islands. A successful raw `RefillZones` request also clears the pending work
  it covered. An omitted or empty `zones` list covers all committed edits. Named IDs clear only
  those pending zones. A raw fill during an open item commit can see temporary geometry.
  Affected zones are refreshed after commit or rollback before saving.
  New traces or ripups schedule another refill before the next route or save.
  An A* search joins each net's unconnected groups on a grid a quarter of the track width or
  finer (0.0125 to 0.025 mm), in 45 degree steps, with the clearance of the net's class and of each neighbour's, the
  edge clearance and the hole clearance. Vias are the kinds the board already has (a through via, or the micro via of
  each layer pair, made like one of the board's own: filled, capped, tented as they are), each at a price by how rare
  it is on the board, so a board of laser micro vias gets micro vias; a drilled via under a part of eight pads or
  more costs more, and a micro via may stand in a pad of its net. A layer the board hardly routes on costs a quarter
  more; a plane layer (an inner layer with a zone and next to no tracks) is open to a stack of micro vias passing
  through and, at two and a half times the length, to a track; a track through another net's pour on an inferred plane
  costs three times its length. A track keeps a little room over its clearance where there is room, and the way found
  on the grid is pulled into straight runs at 0, 45 and 90 degrees with no corner sharper than a right angle. A new
  track that ends part way along another of its net breaks that one there, as KiCad's own router does. Short nets go first; a
  net with no way goes first in the next try (four at most). `ripup: true` takes the nets' old tracks up first. A part
  named in place of a net stands for the nets on its pads, and another net's track lying on one of those pads is taken
  up with its net and routed again, and an old track's end where a pad stood before the exchange is cut back to where it
  still joins something. The router keeps the original track if deleting or shortening it would lose
  contact with any filled island on the same net and layer.
  An explicit `budget` in seconds overrides the default search time (60 s). The ceiling is 300 s or the
  configured route timeout if higher, bounded by the remaining total call time. A time cut reports
  `budget_s` and `budgeted`. Exhausting a search window does not prove a net unroutable.
  With `{route: ["D+", "D-"], ripup: true, atomic: true}`, a failed net or expired search budget skips
  all copper changes for this route, including ripups, trims and automatically added crossing nets.
  The result has `applied: false` and a per-net `would_change` list. Earlier ops retain their normal
  commit boundaries. If `applied: true` comes with a nonzero `deferred` count, KiCad accepted the
  route but queued those updates or deletes while another editor held the items. Check `GetNotices`
  for the merge outcome and read back the affected copper before relying on its final geometry.
  The default `atomic: false` keeps partial routes and reports created KIIDs and lengths
  in `failed[].partial`. A failed grid search reports the closest frontier, up to three blockers with
  clearance deficits at rejected steps, and `pad_escape_impossible` when the search exhausted a single
  source pad without leaving it. Grid safety margins can reject a step with zero physical deficit.
- **`corridor`** measures a straight cross-section in mm without editing the board.
  For example, `{corridor: {from: [139.6, 20], to: [139.6, 21], layer: "In2.Cu", nets: ["D+", "D-"]}}`
  measures the opening around the midpoint. Use `net` for one representative net. The larger resolved
  pair width and gap apply unless overridden by `width` and `gap`. The result includes `flanks`,
  `available_mm`, `required_mm` (two widths, the gap and both outer clearances) and `deficit_mm`.
  Extend the cut into each obstacle to identify both flanks. A free end uses the net clearance.
  This estimate uses the router's geometry and net classes. It cannot certify a route or check custom rules.
- **`place_board`** is the default for new, unrouted boards. Use the pinned `layout-placement` skill to
  group the circuit and decide which pads need short paths. Position the mechanical parts, RF module and
  major ICs with `move` and save. Include their references in `fixed`. The Rust `bp-placement` solver
  preserves these poses, KiCad locks and the side of every footprint. It places the rest in one edit.
  The agent supplies the guidance. The solver runs locally without a model service.

  Send the op alone on a clean, saved board before adding tracks, vias or pours. The following example
  previews a supply capacitor and a switch-node connection. Omit `dry_run` to solve and apply.

  ```json
  {"ops":[{"place_board":{
    "fixed":["J1","U1"],
    "decaps":{"C1.1":"U1.4"},
    "near":[["L1.1","U1.2",2,3]]
  },"dry_run":true}]}
  ```

  Use actual same-net pad names from `find` with `kind: "pad"`. Each `near` entry gives two pad names,
  a target distance in mm and a weight. Include critical power and sense paths, paired signals, antenna
  keepouts and any other design-specific constraints. See `{describe: "place_board"}` for all keys.
  Review the geometry report, including fixed overhangs and missed proximity targets. Read back the
  saved footprints, check KiCad DRC, inspect both sides and verify escape paths before routing.
  Use local edits or the KiStack workflow for boards outside the solver's scope.
- **`place`.** A part goes next to a pin: its pad on the pin's net lands within `within` mm, at one of the four
  rotations square to the pin's part, at the nearest place where its courtyard overlaps no other and its pads keep
  their clearance. A courtyard that overlaps is pushed out the shortest way and centred in a slot between two parts; a
  pad a few hundredths too near a track moves off it by what is missing.
- **A footprint exchange** (`set: refs, footprint: "Lib:Name"` on a board). KiCad places the new footprint where the old
  one stands (in a dropped commit), a pad both have once on the same pad of the old (pad 1, else the first such number in
  natural order; none in common: the old origin), and the old part is updated with that definition: its id,
  reference, value, fields, symbol link and each pad's net (by number) stay.
- **A schematic group.** `pins: {pin: net}` on a new symbol joins each pin to its net with a 2.54 mm wire and the net's
  power symbol (the next free `#PWR` number), or a label where the power library has none. A point may be a pin
  (`"U7.2"`): in a wire (which then runs square between its points), a label's or a symbol's `at`. A group of new symbols that would lie
  over something the sheet has (a symbol, a wire, a label, a sheet symbol) is moved as one, on the 1.27 mm grid, to the
  nearest free room: inside `fit: [x0, y0, x1, y1]` when given, else within what the sheet has drawn; the answer says by
  how much and what it lay over (`fit: false` leaves it where it was asked and names what it lies over). A moved symbol
  takes its field texts with it.

What this model does not know (a custom rule, a rule area's condition) KiCad's check finds, in the same answer.

## The check

Before the first change and after the save the hub runs `kicad-cli pcb drc --schematic-parity` (a board) or `sch erc` (the root schematic)
and answers `check: {by, new: [the findings this edit added, 12 at most], more, elsewhere, left, gone}` (`kedit::check_delta`,
`checkrun::report_of`): each finding is its kind, its items and its place. Two findings are the same one when only a track's length, the place or the items' order differs (a refill changes those); and on a board, a new finding that names none of the nets or parts the call worked on is set apart as `elsewhere` (its count and the first three), since a refill or a file's first save moves such findings about on a large board. About two seconds each on the boards tried
(Board A, 8 layers: 2.0 s). `check: false` leaves it out; a call that changes nothing or does not save is not
checked. After a schematic edit, `nets` is the saved netlist's net of every pin of the parts the call added, moved or
wired by pin (`checkrun::netlist_of`), so no netlist is exported to see that a pin landed on its net.

## By the runtime's capabilities

`api-field-fixes` (the fork's batch 10: a symbol created by its library id is written flattened, text-only fields are
placed as the library has them, a user field named Footprint fills the symbol's own, a partial footprint update keeps a
field's layer, place and visibility). With it (`kedit::FIELD_FIXES`, read from the runtime's manifest): a new symbol is
created as its library id and its texts, Footprint among its fields by name, and a `set` of only a footprint's value
or reference sends that one field's text. KiCad's own placement of a new symbol is still read once in a dropped
commit: that is where the pins are, which `pins`, wires by pin and the move to free room need before anything is
created. Without the capability, the way described above: the whole placed item, `footprint_field`, the whole
footprint without its body.

`sketch-route-width` (SketchRoute honours the net class or `track_width` and names each failure) is not used: see the
benchmark's routing section for the measurement.

## What it keeps

Every command goes through the same gate as a `kicad_ipc` call (`Agents::kicad_call`), so an edit in one call is held
to what an edit in twenty was:

- **The save gate** (`ipc::save_gate`). A save KiCad would not make (the document is unmodified; the board's only
  change is KiCad's own load-time migration) answers `saved: false` with `not_saved`; a real save carries
  `format_upgrade` and `kicad_load_changes` when it wrote those too. `save_warning` says what the file's older format
  cannot hold and was left out, such as "Do not place" on a KiCad 7 board. The commit to main follows only a real save.
- **Refusals.** The plan's approval (`ApprovePlan`, the plan view's actions) is refused before anything is opened or
  locked. An open dialog's `AS_BUSY` is the answer, naming the dialog. KiCad's task gate (`AS_BUSY: a task is
  running`, a check or a refill) is waited out, asked again every 250 ms for at most a minute, so a running check
  does not fail an edit.
- **Read-back.** What `set` puts on symbols (value, fields) is read back from the saved sheet files, a sub-sheet's
  most of all (`kedit::file_prop`): an edit KiCad answered OK but the file does not show is an error, never "done".
  Items KiCad deferred because the person is editing them (`deferred` in the answer) are not read back.
- **The person's KiCad.** With it open the edit lands in their live document, under the agent's name in the Agents
  panel, and waits while they have paused the agent. A document their KiCad has not opened (only the PCB Editor open,
  and the edit is the schematic's) is opened there by Backplane, never by the person (`embed::agent_open`): out of sight
  where the runtime can (`open_hidden`, as the BOM edit does; the frame they see is not switched), else as the editor's
  own tab would (`show_for`); the edit then waits, up to 40 s, until KiCad's IPC reports the document, and goes on.
  When that KiCad cannot open it, the edit goes to the file: the project's headless KiCad beside it opens, edits and
  saves the document, and is retired after when the edit started it (the answer's `file_edit` says so). That is refused
  while the person's KiCad holds unsaved edits of a document of that kind, or another live KiCad has the file open
  (`embed::file_edit_refused`). No answer tells the agent to ask the person to open an editor or tab. Headless, the hub
  opens the document itself; it never closes one.
- **The person first.** While the person is working in that KiCad (a selection or change in the last two minutes,
  `coedit::person_now`), a call that changes anything is answered with what they are doing and changes nothing. The
  agent asks them if its edit touches that, else repeats the call with `person_seen: true`. (Over `kicad_ipc` the agent
  saw `person` on a read before it wrote; one call must not skip that.)
- **The lock.** A free document is taken for the writer; one another thread holds is refused, naming the holder, and
  nobody is queued without asking.

## Ops

Every answer, and every error after KiCad was reached, carries `served_by`: `headless` (kicad-cli api-server), `embedded` (the person's KiCad), `both` (the route changed between two requests), or null (refused before any request). A commit open in one KiCad is never continued in the other: the request is refused and the edit dropped.

Parts are named by reference; lengths are millimetres, angles degrees, layers as KiCad shows them (`F.Cu`).

| Op | What it does |
|---|---|
| `{find: {kind, ...match}}` | The rows of a kind. Board: footprint, pad, track, arc, via, zone, text, shape, net. Schematic: symbol, wire, label, text, junction, no_connect, sheet (a sheet symbol's row: `id, name, file, at, size, page, pins: {name: [x, y]}, sheet`). `fields: true` adds a part's fields, `raw: true` gives KiCad's own items, `limit` (200). |
| `{move: refs, by: [dx, dy]}` | Also `to: [x, y]` and `rot`. Supports addressable field placement: `{move: {ref: "C5", field: "Value"}, by: [dx, dy]}` (or `to: [x, y]`, or `{move: "C5", field: "Value", ...}`). |
| `{set: refs, footprint: "Lib:Name"}` | A board: the footprint exchanged (above), answered with the pads' new places. A schematic: the symbols' Footprint. |
| `{set: refs or {kind, ...match}, ...row keys}` | Change what the row shows: `value`, `fields: {MPN: ...}`, `at`, `rot`, BOM/board attributes (`dnp`, `in_bom`, `on_board` on symbols, `in_pos`, `in_sim`), a zone's `clearance`, `min_width`, `name`, `priority`, a track's `width`, `layer`, `net`. `raw: {...}` merges into KiCad's own item; a symbol's `definition` is refused (its library symbol is not changed by an update: delete and add). |
| `{set: "U1.4" or ["U1.4", "U2.1"] or {kind: "pad", ref?, pad?, id?, ...}, ...pad keys}` | Board only: mutate pads via their owning footprint `definition` (`size`, `shape`, `roundrect_ratio`, `chamfer_ratio`, `teardrop`, `mask_margin`, `paste_margin`, `paste_margin_ratio`, `net`, `rot`, `at`, `clearance`, `drill`, `locked`, `raw`) and refill zones. Reads back KiCad's `UpdateItems` response indexed by pad KIID, surfacing `warnings` (and `unconfirmed: true` / `deferred: true`) if KiCad ignores or defers a change. |
| `{set: {ref, field, at?, rot?, visible?, justify?, text?, size?, bold?, italic?, show_name?, layer?}}` | Addressable field placement for `Reference`, `Value`, `Footprint`, `Datasheet`, `Description`, and custom symbol/footprint fields (also `{set: {ref, field}, at, rot, visible, justify}` or `{set: "C5", field: "Value", ...}`). Moving a schematic field clears `fields_autoplaced` so KiCad keeps the placement. |
| `{add: [{zone: {outline, layers?, net?, ...}}]}` | See Zones below and `{describe: "add.zone"}`. |
| `{add: [...], sheet?, fit?}` | `{track: {from, to, width, layer, net}}`, `{via: {at, size, drill, net, layers}}`, `{wire: [[x, y] or "REF.PIN", ...]}`, `{label: {text, at, type, dir}}` (`dir`: the way the text runs from its anchor, `left` (KiCad's own when none is given), `right`, `up`, `down`: say it for a label on a pin, away from the part), `{junction: [x, y]}`, `{no_connect: [x, y]}`, `{sheet: {name, file, at, size, pins}}` (a new hierarchical sheet: "New files"), `{symbol: {lib, ref, value, at, rot, mirror, footprint, fields, pins}}`, or KiCad's own item with `@type` (a `SchematicSymbolInstance` naming only `definition.id` is placed from its library first, KiCad's definition kept whole, its own keys over it). A new symbol answers with its pins' places. A symbol KiCad gives with no pins and nothing drawn, fields only, is refused unless `allow_empty: true` (#1192: an HTTP library part whose source symbol had not loaded in the headless KiCad up to bp.13.2; place the source symbol itself with the part's fields instead). |
| `{delete: ids or {kind, ...match}}` | A selector must say more than a kind. A selector first ends the call's open commit, so it finds what this call added. |
| `{netclass: {name, clearance, track_width, diff_pair_width, diff_pair_gap, via_diameter, via_drill, patterns}}` | Added or changed (merged), the patterns assigned to it. |
| `{rule: {name, condition, constraints: [{type, min, opt, max}], layer, severity}}` | Custom rules by name (`EditCustomRules`); `{rule: {remove: name}}`. |
| `{refill: true}` or `{refill: []}` | Run KiCad’s full refill, including teardrops and generators. Use `{refill: ["zone-uuid", ...]}` for selected zones only. Subsequent operations read the refreshed geometry. Later copper edits schedule another refill before save. |
| `{route: nets or parts, width, layers, vias, via: {size, drill}, ripup}` | Route what is unconnected on those nets (above). Answers per net: width, length, vias, layers; `failed` with why; `already_connected`. |
| `{place_board: {fixed, decaps?, near?, pairs?, clusters?, keepouts?, power?, nets?, clearance?}, dry_run?}` | Model-guided whole-board placement. Provide at least one pin link or functional cluster. |
| `{place: {ref: "U1.26", ...}, within, pad}` | Each part next to that pin (above). Answers its place, rotation, side and the pad's distance. |
| `{place_footprint: {lib: "Lib:FP", at: [x, y], rot?, layer?, ref?, value?, fields?}}` | Board only: place one footprint (or a list) from a library at `(x, y)` in mm with optional rotation, layer (`F.Cu`/`B.Cu`), ref, value, and fields. Waits out any library load in flight. |
| `{reload_library: "MyLib" or ["A", "B"] or {type?, scope?, nickname?, all?} or true}` | Reload specific symbol/footprint library tables (`ReloadLibrary`) after editing local `.kicad_sym`/`.kicad_mod` files, or load all libraries (`true`/`"all"`/`{all: true}` -> `LoadAllLibraries`). Nicknames resolve in the project first, with global fallback for missing entries. Give `scope: "global"` or `scope: "project"` to restrict lookup to one table. Does not save or run DRC/ERC. |
| `{import_netlist: true or "path.net" or "path.kicad_sch" or {path?, schematic?, netlist?, dry_run?, match_mode?, delete_extra_footprints?, update_footprints?, transfer_groups?, override_locks?}}` | Board only: import a netlist into the board (`ImportNetlist`). Passing `true`, `{}` or a `.kicad_sch` exports a KiCad S-expression netlist via `kicad-cli sch export netlist` first and cleans up the temp file. |
| `{page_settings: "A3" or {size?, user_size?: [w, h], orientation?: "landscape"\|"portrait", portrait?, drawing_sheet?, sheet?}}` | Update paper size (`A5`..`A0`, `USLetter`, `USLegal`, `USLedger`, `ANSI_A`..`ANSI_E`, `User`), orientation, or drawing sheet (`GetPageSettings` + merge + `SetPageSettings`). |
| `{title_block: {title?, rev?, date?, company?, comments?: [...] or {"1": ...}, comment1..comment9?, sheet?}}` | Update title block metadata (`GetTitleBlockInfo` + merge + `SetTitleBlockInfo`), preserving untouched fields. |
| `{revert: true}` | Reload the document from disk, discarding unsaved changes (`RevertDocument` in embedded KiCad, or `CloseDocument` + `OpenDocument` headless). Requires the document lock. |
| `{close: true}` | Close the document in headless KiCad (`CloseDocument`, no-op if already closed). Refused in the person's open GUI KiCad. |
| `{ipc: {type, message}}` | Any `kicad_ipc` command in the sequence; `"$doc"` and `"$project"` stand for the document and its project. |

A selector matches a row's keys: text takes `*` and `?`, a list is any-of, `near: [x, y, radius]` is a place (a track
or wire is near anywhere along it), `sheet` is a sheet's name or path. A reference named outright that is not there
is an error, not a smaller edit.

A row is what an agent reads and, with the same keys, what `set` writes:

| Kind | Row |
|---|---|
| footprint | `id, ref, value, at, rot, layer` (+ non-default `dnp, in_bom, in_pos, in_sim` + `fields`) |
| pad | `id, ref, pad, net, at, pin` (+ `size, rot, layer, shape, teardrop, mask_margin, paste_margin` when present) |
| track, arc | `id, from, to, width, layer, net` |
| via | `id, at, size, drill, net` |
| zone | `id, name, net, layers, priority, clearance, min_width, pad_connection, thermal_gap, thermal_bridge_width, corners, type` (corners is a count) |
| symbol | `id, ref, value, at, rot, lib, unit, sheet` (+ non-default `dnp, in_bom, on_board, in_pos, in_sim` + `fields`) |
| wire | `id, from, to, type` |
| label | `id, text, at, type` |
| text | `id, text, at, size, rot, justify` and board `layer` |
| shape | `id, layer, shape_type, width, fill` and geometry below |

How an item is written back: the hub reads KiCad's own item, changes what the op names and sends it whole, so a field's
text style, a zone's outline and every setting the row does not show stay as they were. A zone goes without its fills
(KiCad refills it), a footprint without its body unless a field in it changed, a symbol without its library body; a
symbol is updated on its own sheet, so one `set` reaches every sheet of a hierarchy.

## Zones

Use `outline` (alias `corners`) with three or more points in mm. Choose `layer` or a nonempty `layers` array.
The default is F.Cu. The `corners` field returned by `find` is a count. Use `raw: true` for geometry.

Both `add` and `set` accept `name`, unsigned `priority`, and `layers`. Copper also takes `net`, `clearance`,
`min_width` (alias `min_thickness`), `pad_connection` (aliases `connection` and `zone_connection`), `thermal_gap`
and `thermal_bridge_width` (aliases `thermal_spoke_width` and `thermal_width`). Choose one spelling per setting.
The connection modes are `thermal`, `full`, `pth_thermal`, `none` and `inherited`.

For a rule area omit copper settings. On creation `keepout: true` blocks tracks, vias and copper pours.
Flat boolean flags `keepout_tracks`, `keepout_vias`, `keepout_copper`, `keepout_pads` and `keepout_footprints`
imply a rule area and override those defaults. Alternatively, use `keepout: {tracks: true, vias: true}`
to block exactly the restrictions marked true in the object (`tracks`, `vias`, `copper`, `pads`, `footprints`).

## Board graphics and text

```json
{"add":[
  {"shape":{"shape_type":"rounded_rect","from":[20,20],"to":[50,40],"radius":2,"layer":"Edge.Cuts"}},
  {"text":{"text":"REV A","at":[25,25],"size":1,"justify":"left","layer":"F.SilkS"}}
]}
```

Use `from` and `to` for a `segment` or opposite corners of a `rect`. A `rounded_rect` adds a corner
`radius`. Use half the shorter dimension for a slot. An `arc` takes `from`, `mid` and `to`, a `circle`
takes `center` and `radius`, and a `poly` takes an array of `points` and closes automatically.
The default stroke `width` is 0.05 mm and `fill` defaults to false. Use `set` to edit the same
geometry keys on an existing shape. For example, `{"set":{"kind":"shape","id":"…"},"width":0.1}`.

Text takes a scalar size or `[width,height]` in mm, `rot` in degrees and `justify` of `left`,
`center` or `right`. Board text defaults to F.SilkS. Omit the layer for schematic notes.

## Schematic capture

Never use global labels. Wire local connections directly and use `type: "local"` for individual signals spanning a
sheet. Use buses with entries for groups, hierarchical sheet pins and matching `type: "hierarchical"` labels across
sheets, and power symbols for rails. Plans reject `global: true`. Add buses and sheet interfaces separately after
drawing a plan. The saved-sheet audit flags every `global_label`, including paired labels that pass ERC.

Seven ops draw and check a whole schematic from a plan (`src/kicad/sch_tool.rs`, `sch_plan.rs`, `sch_audit.rs`,
`sch_sym.rs`); the bundled `kicad-schematic-capture` skill is the workflow and `references/plan-format.md` in it the plan's
fields and worked patterns. Six of them do not open the document in KiCad: they go in a call of their own (mixed with
other ops, or with `create`, the call is refused) and are answered with `saved: false`, `served_by: null`.

| Op | What it does |
|---|---|
| `{pins: "Lib:Sym" or [...] or {symbols, rot?, mirror?: "x"\|"y", unit?, at?, mm?}}` | Each library symbol's pins per unit: number, name, type, the side it leaves the body, its offset from the symbol's `at` in plan units (1.27 mm, y down; `mm: true` for millimetres, `at` for sheet places), hidden; the body box; description, footprint, power. KiCad's own transform (rotation counter-clockwise, then mirror). Libraries: the project's `sym-lib-table` (`${KIPRJMOD}`, `*_SYMBOL_DIR`), a `.kicad_sym` in the project folder, then the runtime's installed libraries; `extends` resolved. A name not found answers the nearest names. |
| `{localsym: {symbol: "Lib:Sym", pins: {"5": "input"} or ["5=input"], nick?}}` | A project copy of the symbol (and the symbol it `extends`) with those pins retyped, in `<project>/<nick>.kicad_sym` (nick defaults to the project folder's name, and may not be an installed library's), entered in the project's `sym-lib-table`; a symbol of the same name in it is replaced. For an ERC pin conflict the drawing cannot cure (a strap pin typed bidirectional tied to a rail). Answers `next: {reload_library: nick}` for a KiCad that has the project open. |
| `{plan_check: {plan, expect?, partial?, layout?, nets?, max?}}` | The plan (inline, or the absolute path of its `.json`) laid out and checked without KiCad: blocks sized and arranged on the paper clear of the frame and title block (`rows` answered), matching local labels connected across blocks on the sheet, then every finding: KiCad's ERC pin-type matrix (`pin_conflict`), `needs_pwr_flag` / `flag_not_needed`, `pin_unconnected`, `wire_end_free`, `wire_over_pin`, `stub_joins`, text over text/pins/symbols/wires, `symbol_overlap`, `no_room`, `out_of_bounds`, missing `fp`/`mpn`, and as advice `text_tight`, `wire_cross`, `wire_detour`, `wire_long`; with `expect` (text `NAME: REF.PIN ...`, its file, or `{name: [pins]}`) the netlist diff (`pin_missing`, `net_split`, `net_extra`, `net_name`...; `partial` compares only the parts drawn so far). Places are in plan units, block-local: `[12, -6] in "MCU"`. Answers `clean`, `stats`, `rows`, `counts`, `findings` grouped by kind with the fix, `summary`. |
| `{plan_apply: {plan, expect?, force?, clear?}}` | A key the op, the plan, a block, a part or an entry does not have is refused by name (`plan_check` too). The plan drawn in this call: refused with the findings, nothing changed, while `plan_check` would find any (`force: true` draws it anyway). Expanded in the hub into ordinary ops: on an existing sheet the old drawing deleted first (`clear: false` keeps it), each delete `optional: true` so that what an earlier one took with it (a wire's junctions) is no error, and `page_settings` / `title_block` set; with `create: true` the plan's paper and title block become the new file's. Then symbols (multi-unit parts, fields placed per unit, power symbols `#PWR`, flags `#FLG`), wires, junctions, labels with `dir`, no-connects, block rectangles and titles, notes, the net-colour legend, and the net classes with their colours, every `add` with `fit: false`. It may share a call with other ops. The sheet is the one whose file is the call's `path`: the root schematic, or a sub-sheet's file (its every op, the clear's deletes too, names that sheet, so nothing on another sheet is touched); a file that no sheet of the project uses, or that several sheets share, is refused with nothing changed. |
| `{audit: {erc?, max?}}` | The saved sheets (the root and every sub-sheet) read back and checked as `plan_check` checks a plan (pins unconnected, wire ends free, text over text, overlaps, off-grid, power orientation, out of bounds), plus `kicad-cli sch erc` (`erc: false` leaves it out). Answers `AUDIT CLEAN` or the findings grouped by kind. |
| `{nets: {expect?}}` | KiCad's own netlist of the saved schematic (`kicad-cli sch export netlist`), as `NAME: REF.PIN ...` rows; with `expect` the diff and `NETLIST MATCHES` or what differs. |
| `{render: {blocks?, boxes?: [[x, y, w, h]], dpi?, inline?}}` | The saved sheet as a PNG, and each block rectangle (`blocks: false` leaves them out) and each `boxes` area (mm) zoomed, through `viewer_render`'s renderer; the pictures come back inline unless `inline: false`. |

`plan_apply` checks the plan again before drawing, so a plan cannot reach the sheet with a finding unless `force` says so. The
plan, not the sheet, is the source: a redraw after a fix starts from an empty sheet, and a hand edit made since is gone.

## It describes itself

An agent that could not find what `kicad_edit` takes read `strings _pcbnew.kiface` and protobuf descriptors for the
names (thread demo-review). Now the tool answers (`native/host/src/kicad/kedit/describe.rs`):

- `{ops: [{describe: true}]}`, with no `path`: every op by stage (discover, project, library, schematic, board_setup,
  layout, routing, document), each with where it runs, how it takes effect (`read`, `commit`, `immediate`, `offline`)
  and what follows its verb. With a `path`, only the ops of that kind of document.
- `{describe: "route"}`: one op's keys (`fields` inside the verb's object, `beside` next to the verb), each key's type,
  its `values` where the set is closed, `required`, examples that are valid calls, notes. `{describe: "add.zone"}` one
  item of `add`; topics `add`, `kinds` (each kind's row), `selector`, `create`, `answer`, `capabilities`, `workflow`
  (the op or tool for each stage from an empty folder to fabrication files). A word that is no op finds one
  (`autoroute` is `route`; `decoupling` finds `place`).
- The registry is what the dispatcher goes by: `verb`, the list in every error and the preflight read
  `describe::OPS` and the modules' rows (`kedit::EXTRA`: `STACKUP`, `LIBRARY`), so an op cannot run undocumented
  (`describe_runs_in_a_call_and_a_wrong_name_is_told_the_right_one`).
- An op object no verb names is told the nearest one (`rout`: did you mean `route`?), the op a common word stands for
  (`update`: use `set`; `save`: kicad_edit saves itself), or that the word is an item of `add` (`zone`), with the
  `describe` call that shows the keys. A key one or two edits from one the op has (`ripip`, `trackwidth`) is refused
  before anything runs, with the right key; a key far from every name is left to the op.

Raw IPC commands, messages and enum values are `kicad_ipc {describe: "GetBoardStackup"}` (the runtime's own
descriptors); the running KiCad's version and capability list are `kicad_ipc_status`.

## Stackup and libraries

| Op | What it does |
|---|---|
| `{stackup: "get" \| "presets" \| {preset?, copper_layers?, thickness?, outer_copper?, inner_copper?, copper?, dielectrics?, layers?, mask?, silk?, finish?, impedance_controlled?, edge_connector?, edge_plating?}}` | Board: the physical stackup read as rows, or changed (`kedit/stackup.rs`). Before enabling more layers, the op checks the thickness of every copper layer, mask and dielectric ply in whole nanometres, the total thickness and the material properties. Layer increases use `SetBoardEnabledLayers` before `UpdateBoardStackup`, preserving technical layers and verifying both counts. Named colours survive on matching layers and plies. KiCad derives board thickness from the physical build. For layer removal (refused if occupied) or a runtime without live support, a single stackup op is written to the saved board's text under the guards of any write of that file (the turn's snapshot, the document's lock, the person's unsaved edits) and KiCad reads the board again. That way is taken only for one stackup op alone in a saving call whose board KiCad says is unmodified (`GetDocumentModifiedState`): reading the file again drops what KiCad holds unsaved, so unsaved changes, a state KiCad does not say, `save: false` or other ops in the call are refused with the stackup unchanged (`Run::stackup_by_file`). |
| `{lib_table: "list" \| "plugin_types" \| {action, kind?, scope?, name, uri?, type?, ...}}` | The project's or global `sym-lib-table` / `fp-lib-table`: list, add, update, upsert, remove, `create_lib` (`kedit/libtable.rs`). |
| `{lib_items: {library, query?, limit?, offset?}}`, `{lib_item: {id}}` | The running KiCad's own view of a library and of one entry, plugin libraries included (`kedit/parts.rs`). |
| `{lib_save: {id, from \| definition \| footprint_id, overwrite?}}`, `{lib_import: {library, source_path \| source_text \| source_library, names?, rename?, overwrite?, dry_run?}}` | One entry saved into a project library, or a vendor library imported into one. |

None of the library ops opens a commit or saves the document; with `stackup` they are named in a later op's error as
already applied.

## kicad_ipc, made forgiving

`kicad_ipc` stays the raw way in, for what `kicad_edit` lacks. Three things no longer cost a request each
(`Agents::tool_kicad_ipc`):

- a write to a document nobody holds takes its lock (`kicad_gate_take`); a document another thread holds is refused as before;
- a command that finds its document closed opens it and runs again; `"$doc"` for a document the person's KiCad has not
  opened opens it there first (`embed::agent_open`), never asking the person;
- a short or misplaced command name is completed (`GetItems`, `kiapi.board.commands.CreateItems`), and `"$doc"` /
  `"$project"` in a message stand for the open document and its project. Only the name is completed: a misspelt field
  in the message is still KiCad's error.

## Library inspection & multi-PCB matching

- **`{lib_inspect: "Lib:Name" | {id?, symbol?, footprint?, ids?, kind?, library?, name?}}`** (`native/host/src/kicad/klib.rs`): read-only inspection across project + global `sym-lib-table` / `fp-lib-table` (including nested `(type "Table")` entries; project overrides global). Returns symbol `pins` (`number`, `name`, `electrical_type`, `pos`, `orientation`, `length`, `unit`, `hidden`), `default_footprint`, `fields`, `units`, `body_bbox` (resolving `(extends ...)`), and footprint `pads` (`number`, `type`, `shape`, `at`, `rot`, `size`, `drill`, `layers`), `courtyard_bbox` / `courtyard_size`, and resolved 3D `models`. Standalone calls run offline without opening KiCad.
- **`{lib_search: "query" | {query?, kind?: "symbol"|"footprint"|"all", library?, scope?: "project"|"global"|"all", limit?}}`**: fast read-only search across project and global symbol/footprint libraries (or lists available libraries when `query` and `library` are empty).
- **Exact multi-PCB document matching** (`Agents::match_open_document` in `agents/design.rs`): when two `.kicad_pcb` files share a single `.kicad_pro`, `GetOpenDocuments` and `OpenDocument` match `board_filename` (and reject conflicting `project.path` or ambiguous unnamed docs) rather than silently targeting `documents[0]`, while preserving hierarchical sheet selection for `DOCTYPE_SCHEMATIC`.

## For Claude

`kicad_edit` is listed with `_meta["anthropic/alwaysLoad"]` to a thread whose project has a board or schematic
(`Agents::has_design`), so its definition is in the first request instead of behind a tool search.

## Tests

`cargo test kedit` (the rules and the driver against a stand-in KiCad) and `cargo test kroute` (the shapes, the router
and the placement, pure), and `cargo test sch_tests` (schematic capture: pins, the plan's layout, findings, netlist diff, ops, localsym and
audit against a small library written by the test). Against a real KiCad: `python3 test/kipc_bench/bench.py e2e WORK` runs each benchmark task as
one `kicad_edit` call and compares the saved files with the reference item for item; with
`KIPC_BENCH_TASKS=test/kipc_bench/tasks2.json` it runs the design tasks (route, place, a schematic group, a footprint
exchange, a real 8-layer board) as the fewest calls and holds each to its rules: DRC or ERC with nothing new, every net
connected, the spec met ([the benchmark](kicad-ipc-bench.md)).
