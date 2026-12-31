# Management panels

Panels about the open design, beside it: BOM, Checks, Lifecycle (later Plan and Review). They sit in the viewer pane under the design
(the embedded KiCad, or Backplane's Board, Schematic, 3D and Split viewers): a slim tab strip along the bottom of the pane, and the open
panel at the pane's right side or bottom. Everything a panel shows is hub data, so the phones can draw the same panels.

## State

Per project, the hub keeps which panel is open, its side (`right`|`bottom`) and size in px (`<home>/mgmt/panels.json`, at most 200
projects, the oldest dropped). A press on a tab is drawn at once and confirmed by the hub's state.

- `mgmt.watch {project}` → `{digest, project, state, data}` (`data`: each panel's value as published so far, by id): a client shows this project's design. Every panel starts (or refreshes) what it
  publishes for the project. `project` is any absolute path of the project (its `.kicad_pro`, board, schematic or folder).
- `mgmt.panel {project, toggle?, open?, side?, size?}` → `{digest, state}`: `toggle` opens a panel or shuts it when it is the open one;
  `open` names one or `""`; a new `side` takes that side's default size unless `size` is given; `size` is clamped to 160–1600.

## Info

- `mgmt.state.<digest>`: `{project, open, side, size, panels: [{id, label}]}`; `panels` are the tabs, in order.
- `mgmt.<panel>.<digest>`: `{project, badge: {n, tone}, ...}`; the tab shows `n` (when above 0) in `tone` (`warn` or `bad`).

`<digest>` is the project's digest (`kicad/kserve.rs digest` of the `.kicad_pro` path), as in `editor.kicad.<digest>`.

## BOM (`mgmt.bom.<digest>`)

`{badge, source, at, parts, missing_mpn, dnp, more, lines: [{id, refs, qty, value, footprint, mpn, mfr, fab, dnp}]}`

- `source`: `kicad` while the project's GUI KiCad has its schematic open (GetItems over its API once a second: an edit in KiCad, or an
  agent's through it, shows before it is saved), else `file` (the saved schematic and its child sheets, up to 64 files in all, read again within a second of
  a save).
- Parts share a line only when value, footprint, manufacturer, MPN, DNP and supplier code agree. The code (`fab`) comes
  from the symbol's `LCSC` field. Case differences in the code are ignored and a blank assignment stays separate.
  Lines are in natural order of their first reference (`id`). The panel sends at most 400 lines within 64 KiB.
  `more` counts omitted lines. Totals, lifecycle checks and design review use the full list.
- Once a populated line has a part number or supplier code, the badge counts missing MPNs on populated lines.
- A press on a line selects its parts in the open KiCad and lights them in the viewers (`editor.kicad.select`).
- Each populated line with an MPN or a fab number carries `key` (`mpn:<MPN>` or `fab:<number>`) and `stock`. A quote includes
  `model` when the catalogue supplies it. Status is `in`, `low` (under five builds' worth), `out` (fewer than `need`), `unknown` or `checking`.
  `boards` is the first ordered board fab file's `qty` (`order != false`), defaulting to one. Stock and price breaks use the combined `need` across
  all boards and all populated lines drawing from the same catalogue item. `readiness.extended_fee_est` counts each distinct
  extended item once. `cost` is for one board, over `priced` of `lookups` lines.
  A conflicting supplier code, model or manufacturer leaves the quote unpriced and records `stock.conflict` with
  `field`, `asked` and `got`. The badge also counts lines out of stock, mismatched quotes and codes assigned to different MPNs.
  `readiness.conflicts` counts those disputed codes. Their lines carry `ambiguous_mpn: true` and stay out of lifecycle checks.
- What a line says of its part, each with `checked` (unix seconds of the reading; the design review reads these, never the parts search;
  a field is absent while the part was never checked):
  - `stock: {status, stock, need, price, class, fab, at, checked}`: the fab's stock at the project's quantity (`need`);
  - `library: {class, checked}`: the fab's library class, `basic`, `preferred` or `extended`;
  - `lifecycle: {status, words, source, checked}`: `status` is `active`, `nrnd`, `eol` (EOL, obsolete, discontinued) or `unknown`;
    `words` are the distributor's own ("Obsolete", "Not Recommended for New Designs", "" when it states none). The `source` is `mouser` or `digikey`.

## BOM edits

`mgmt.bom.edit {project, refs, field, value}` → `{via, changed}` sets `mpn` (the MPN field, or the MPN alias the symbol has), `fab`
(`LCSC`), `value`, `footprint` (`Library:Name`) or `dnp` (`yes`|`no`) on every symbol (each unit) of a line. Only standard symbol fields and
the DNP attribute are written; a new MPN or LCSC field is hidden.

- `via: "kicad"`: the project's GUI KiCad has the schematic open. One commit (BeginCommit, UpdateItems, EndCommit with the words
  "BOM: MPN of R1, R2 = …"), not saved: Ctrl+Z in KiCad takes it back, and the person saves it with the rest.
- `via: "file"`: no KiCad has it open. The headless KiCad writes and saves it while the hub holds the schematic's named lock
  (`agents/design.rs`, one writer); an agent holding the lock gets the edit refused with its name.

## Stock

For example, C1, C2 and C3 resolve to the same catalogue item and C4 is DNP. Five boards need 15 units.
With 12 available, all three populated lines show `out`. At the 15-unit price of $0.01 each, these parts cost
$0.03 per board. The estimated extended fee applies once for the item.

The fab's stock comes from the `pcbparts` MCP server (Settings › Agents › MCP servers can turn it off: `mcp.pcbparts`; the tests' stand-in is
`BACKPLANE_PCBPARTS_URL`), through the hub (`kicad/parts.rs`): a fab number by `jlc_get_part`; an MPN by `jlc_get_part`, then
`jlc_stock_check` (it also finds parts out of stock), then the fab number's price breaks; a part found before (within 7 days) is asked
by its fab number only, one call. One worker asks, one call every 3 s at most and 300 an hour. What waits goes up to 50 parts in one
`jlc_get_parts` call (the fab's daily snapshot); a part it does not settle for certain (not found, gone, no price steps, an MPN several
makers have), and every part of a call that failed, gets the lookup above, alone. The weekly `jlc_stock_history` reads come after all
stock, one part a call. `BACKPLANE_PARTS_BATCH=0` asks every part alone, its history right after it. Answers are cached 6 h (a failure 15 min), outlive a restart through the history's last sample, and are
refreshed on that schedule while a BOM shows them. A 429 pauses every lookup for the `retry_after` it names (at least a minute, doubled
for each limit in a row, at most 30 minutes; the key goes back to the head of the queue, never retried in a loop), and the BOM says
"Stock check paused" (`paused`). A call is one `curl`: the MCP session is opened once per URL and kept for 30 minutes (`mcpx/health.rs`); a server
that no longer knows it is asked once more on a new one, and nothing else is sent twice. A typed MPN is looked up once it is on the line, never per keystroke. `mgmt.bom.alts {project, fab, need}` → `{alternatives: [{fab, model, mfr, stock, class, price,
package}]}` asks `jlc_find_alternatives` on demand.

## Lifecycle (`mgmt.life.<digest>`)

`{badge, counts: {active, nrnd, eol, unknown}, samples, since, boards, parts: [{key, id, refs, mpn, lifecycle, stock, price, n, first,
last}], bom: {cost: [[day, $ a board]], instock: [[day, lines in stock]], lines}}`; `mgmt.life.part {project, key}` → `{key, samples:
[{at, stock, price, lifecycle, class}]}`.

- The panel puts EOL and NRND parts first before applying its limits of 400 rows and 64 KiB. `more` counts hidden rows.
  Very long charts retain the same recent days for stock and cost. `bom.earlier` counts earlier days omitted from the message.
  Lifecycle readings record the queried `life_mpn` and `life_mfr` (when known). A supplier code must match the requested model before enrollment.
  Older supplier readings without a known MPN are checked again. A lifecycle reading does not refresh the stock quote.
- History: `<home>/parts/history/<key digest>.jsonl` (`kicad/parthist.rs`), one sample a line, appended at every fresh stock answer and
  lifecycle reading, and the fab's own recorded stock changes (`jlc_stock_history`, once a week a part, through the same limits;
  `source: "fab_history"`, stock only: the service records changes that leave 1,000 or fewer, so the graphs have a past from the first
  day for parts that ran low); at most 2000 a part (past 2500 the oldest go). It starts when Backplane first looks a part up; with one reading the
  panel says so and shows the values it has.
- Lifecycle readings: `mouser_get_part`, ten parts a call, each part once a day, at most 40 calls a day (the distributors' allowance is
  shared), full calls 5 s apart and one of fewer parts at most each minute; an outage is tried again after 5 min, doubled each time to an hour, inside the 40; a quota, or an error said as an
  answer, checks nothing and ends the day's calls; mapped to active, NRND, EOL or unknown (Mouser states none for most parts: unknown). The badge counts NRND and EOL parts (`bad`
  with any EOL).

## Checks (`mgmt.checks.<digest>`)

One list of everything that checks the design: DRC and ERC (`kicad/checkrun.rs`, kicad-cli on the saved files) and the sources other parts
of the hub add (the design review's fab rules, BOM, outputs, assembly, mech, agent-judged datasheet checks). The value is the checks
summary (`kicad.checks.<digest>`: `drc`, `erc`, `sources`, `order`, `chip`) plus `badge` (errors and warnings; red with an error), `total`
and `groups` (by source and rule, worst first, each with its count `n` and its first rows within the info's size; `kicad.checks.list` has
the rest). A row: `{id, source, severity, rule, title, names, doc}`.

- Each check's `state`: `none`, `running`, `deferred` (waiting for memory, a heavy job in KiCad or, for a run nobody asked for, another `kicad-cli`: `reason`), `fresh`, `stale` (the design
  changed since), `failed` (`reason`). Background runs leave KiCad's library checks out (`note`); `kicad.checks.run {full: true}` runs them too.
- Background checks use `kicad-cli` on saved files, including after an agent releases the document. Unsaved edits can mark a prior
  editor result stale. Only an explicit Run or agent request can run checks in the editor and place markers on its canvas.
- Local background checks run at low priority. DRC and ERC run side by side when memory allows. When this machine is short
  of memory (or busy) and the setting `checks.remote` names another machine of the person's (an ssh destination with the same KiCad
  build, `checks.remote.cli` or found by the runtime's name), the project's design files are copied there and the run goes there
  (`ran_on` says where; the same findings, checked on Board_A: 558 of 558). Never to a Boat. Empty (the default): never off this machine.
- A row pressed (or reached with up/down): `kicad.checks.focus {project, id}` selects and zooms its items in KiCad's editor for it (board for
  DRC, schematic for ERC) and lights them in the viewers. "Fix with agent": `kicad.checks.fix {project, id}` -> `{text}`, sent as the
  thread's next message. The chip in the editor's row ("DRC 12 · ERC 3") opens the panel.
- Gerbers vs board (kicad/gerber/compare.rs) is a source of its own, `gerbers` ("Gerbers vs board"): each difference a finding, its rule the
  layer, a `file` anchor at its place; a press on one opens the Gerbers tab compared with the board on that layer, the difference lit and zoomed on.
- Another source: `checkrun::set_findings(hub, pro, source, findings: Vec<findings::Finding>, meta) -> Result<(), String>` (or the RPC
  `kicad.checks.set {project, source, findings, meta}`) replaces that source's findings for the project. `meta.label` names it ("Fab rules"),
  `meta.judged: true` marks every row of it "agent-judged" (with `meta.confidence`; put the datasheet page in a finding's `detail`). An empty
  finding `id` is made from its anchors (stable across runs when they carry KIIDs or names). It reads `stale` once the design on disk
  changes after the set, like DRC; set it again to refresh. `summary.sources.<source>` = `{label, state, counts, at, rev, meta, judged}`;
  the panel filters by source and severity and searches words over all of them.

## Adding a panel

Hub side (`native/host/src/kicad/<yours>.rs`): implement `mgmt::Panel` and call `mgmt::register(Arc::new(YourPanel))` from your `start`:

```rust
pub trait Panel: Send + Sync {
    fn id(&self) -> &'static str;          // "checks": the tab's id, the info key's middle part
    fn label(&self) -> &'static str;       // "Checks": the tab's words (the client translates)
    fn watch(&self, hub: &Arc<Hub>, project: &str);   // a client shows the project: publish (or refresh) for it
    fn opened(&self, hub: &Arc<Hub>, project: &str) { self.watch(hub, project) }   // the person opened the panel
}
```

Publish with `mgmt::publish(hub, "checks", project, json!({"badge": {"n": 3, "tone": "bad"}, ...}))` whenever the data changes (it is
bounded by the hub's info: 64 KiB). `mgmt::is_open(project, "checks")` says whether the panel is open there now.

Client side (`native/gpui/src/screens/mgmt_<yours>.rs`): `pub fn body(app: &mut Backplane, data: &Value, light: bool, cx: &mut Context<Backplane>) -> AnyElement`
draws the panel from the hub's value (`Value::Null` until it comes), and one line in `screens/mgmt.rs` `VIEWS`:
`View { id: "checks", body: super::mgmt_checks::body }`. The host draws the tab, the badge, the edge and the dock buttons. Its key is in
`keys.rs` (`mgmt-checks`, Alt+Shift+C).

## Keys

Alt+Shift+B (BOM), Alt+Shift+C (Checks), Alt+Shift+L (Lifecycle) open or shut a panel; they are in the key sheet and can be rebound.
While KiCad has the keyboard, its keys are KiCad's.

## Tests

`kicad::{mgmt, bompanel, bomedit, parts, parthist, lifepanel}`, `mcpx::health` (hub); `screens::{mgmt, mgmt_bom, mgmt_life}` (client);
`test/kicad_embed/embed_mgmt_e2e.sh` (stand-in parts server: `test/kicad_embed/lib/pcbparts_stub.py`).
